//! The table-driven scanner shared by programming and scripting languages.

use super::{Role, Spans};

/// How one kind of string literal opens and closes.
pub(crate) struct Quote {
    pub open: &'static str,
    pub close: &'static str,
    /// Backslash escapes the next character.
    pub escapes: bool,
    /// May continue onto following lines.
    pub multiline: bool,
}

pub(crate) const fn q(open: &'static str, close: &'static str) -> Quote {
    Quote { open, close, escapes: true, multiline: false }
}
pub(crate) const fn qm(open: &'static str, close: &'static str) -> Quote {
    Quote { open, close, escapes: true, multiline: true }
}
pub(crate) const fn raw(open: &'static str, close: &'static str) -> Quote {
    Quote { open, close, escapes: false, multiline: true }
}

pub(crate) mod flag {
    /// `name(` is colored as a function call.
    pub const CALLS: u32 = 1;
    /// `Capitalized` identifiers are types.
    pub const CAPS_TYPES: u32 = 2;
    /// `@name` is an annotation.
    pub const AT_META: u32 = 4;
    /// A line starting with `#word` is a preprocessor directive.
    pub const PREPROCESSOR: u32 = 8;
    /// `/…/` can be a regular expression literal.
    pub const REGEX: u32 = 16;
    /// `$name`, `${name}` and `$(name)` are variables.
    pub const DOLLAR_VARS: u32 = 32;
    /// `:name` is a symbol.
    pub const SYMBOLS: u32 = 64;
    /// Keywords match regardless of case.
    pub const NO_CASE: u32 = 128;
    /// `'` starts a lifetime or type variable unless it closes right after one character.
    pub const TICK_NAMES: u32 = 256;
    /// Block comments nest.
    pub const NESTED_COMMENTS: u32 = 512;
    /// `-` may appear inside identifiers.
    pub const DASH_IDENT: u32 = 1024;
    /// `ALL_CAPS` identifiers are constants.
    pub const CONSTANTS: u32 = 2048;
    /// `#[…]` is an attribute.
    pub const HASH_ATTR: u32 = 4096;
    /// A line comment marker only counts at the start of a line or after whitespace.
    pub const COMMENT_NEEDS_SPACE: u32 = 8192;
    /// The first word after `(` is the function being applied.
    pub const LISP_CALLS: u32 = 16384;
    /// Line comments only count when they start the line (assembly labels, vim, batch).
    pub const COMMENT_LINE_START: u32 = 32768;
    /// A name that is being declared (`void run(`, `name() {`) is a function.
    pub const DEFINITIONS: u32 = 1 << 16;
    /// `.name` is a property and `name:` inside braces is a key.
    pub const PROPERTIES: u32 = 1 << 17;
    /// `@name` is part of the language rather than an annotation.
    pub const AT_KEYWORD: u32 = 1 << 18;
    /// `@name` is an instance variable.
    pub const AT_VARIABLE: u32 = 1 << 19;
    /// The name after `let` is a variable.
    pub const LET_VARIABLE: u32 = 1 << 20;
    /// Strings can contain code: `${…}` in templates, `$(…)` and `$name` in shells.
    pub const INTERPOLATE: u32 = 1 << 21;
}

/// How deeply code inside strings inside code is followed.
const MAX_DEPTH: u8 = 8;

pub(crate) struct Lang {
    pub names: &'static str,
    pub keywords: &'static str,
    pub literals: &'static str,
    pub types: &'static str,
    pub builtins: &'static str,
    /// Keywords after which the next identifier names a type.
    pub type_intro: &'static str,
    /// Keywords after which the next identifier names a function.
    pub func_intro: &'static str,
    pub line_comments: &'static [&'static str],
    pub block_comments: &'static [(&'static str, &'static str)],
    pub quotes: &'static [Quote],
    pub flags: u32,
}

pub(crate) const BASE: Lang = Lang {
    names: "",
    keywords: "",
    literals: "",
    types: "",
    builtins: "",
    type_intro: "",
    func_intro: "",
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    quotes: &[q("\"", "\""), q("'", "'")],
    flags: flag::CALLS,
};

fn in_list(list: &str, word: &str, no_case: bool) -> bool {
    !list.is_empty()
        && list.split_ascii_whitespace().any(|k| if no_case { k.eq_ignore_ascii_case(word) } else { k == word })
}

/// A per-file word lookup, so long keyword lists are not re-split for every identifier.
struct Words<'a> {
    map: std::collections::HashMap<std::borrow::Cow<'a, str>, Class>,
    no_case: bool,
}

#[derive(Clone, Copy)]
enum Class {
    Role(Role),
    TypeIntro,
    FuncIntro,
}

impl<'a> Words<'a> {
    fn new(lang: &'a Lang) -> Self {
        let no_case = lang.flags & flag::NO_CASE != 0;
        let mut map = std::collections::HashMap::new();
        // Later entries win, so keywords are inserted last.
        for (list, class) in [
            (lang.builtins, Class::Role(Role::Builtin)),
            (lang.types, Class::Role(Role::Type)),
            (lang.literals, Class::Role(Role::Number)),
            (lang.keywords, Class::Role(Role::Keyword)),
            (lang.type_intro, Class::TypeIntro),
            (lang.func_intro, Class::FuncIntro),
        ] {
            for w in list.split_ascii_whitespace() {
                let key = if no_case { w.to_ascii_lowercase().into() } else { w.into() };
                map.insert(key, class);
            }
        }
        Words { map, no_case }
    }

    fn get(&self, word: &str) -> Option<Class> {
        if self.no_case {
            self.map.get(word.to_ascii_lowercase().as_str()).copied()
        } else {
            self.map.get(word).copied()
        }
    }
}

pub(crate) fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

pub(crate) fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// End of the line containing `i` (the position of the newline, or the end).
pub(crate) fn line_end(b: &[u8], i: usize) -> usize {
    b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p)
}

/// End of a number literal starting at `i`.
pub(crate) fn number_end(b: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    let radix = b[i] == b'0' && matches!(b.get(j), Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O'));
    while j < b.len() {
        let c = b[j];
        if c.is_ascii_alphanumeric() || c == b'_' {
            j += 1;
            // Exponent sign: 1e-5.
            if !radix && matches!(c, b'e' | b'E') && matches!(b.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
        } else if c == b'.' && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
            j += 2;
        } else {
            break;
        }
    }
    j
}

/// End of a quoted literal whose opening delimiter ends at `from`.
pub(crate) fn quoted_end(s: &str, from: usize, quote: &Quote) -> usize {
    let b = s.as_bytes();
    let close = quote.close.as_bytes();
    let mut j = from;
    while j < b.len() {
        if quote.escapes && b[j] == b'\\' {
            j += 2;
            // Never stop inside a multi-byte character.
            while j < b.len() && !s.is_char_boundary(j) {
                j += 1;
            }
            continue;
        }
        if b[j..].starts_with(close) {
            return j + close.len();
        }
        if b[j] == b'\n' && !quote.multiline {
            return j;
        }
        j += 1;
    }
    b.len()
}

/// The position of the bracket closing the one just before `from`, skipping quoted text.
fn closing(b: &[u8], from: usize, open: u8, close: u8, limit: usize) -> Option<usize> {
    let mut depth = 1;
    let mut j = from;
    let end = b.len().min(from.saturating_add(limit));
    while j < end {
        let c = b[j];
        if c == b'\\' {
            j += 1;
        } else if matches!(c, b'"' | b'\'' | b'`') {
            j += 1;
            while j < end && b[j] != c && b[j] != b'\n' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
        j += 1;
    }
    None
}

/// A string whose embedded code is colored as code. Returns where it ends.
fn interpolated(lang: &Lang, s: &str, start: usize, quote: &Quote, base: usize, out: &mut Spans, depth: u8) -> usize {
    let b = s.as_bytes();
    let shell = quote.open == "\"";
    let mut segment = start;
    let mut j = start + quote.open.len();
    while j < b.len() {
        if b[j] == b'\\' {
            j += 2;
            while j < b.len() && !s.is_char_boundary(j) {
                j += 1;
            }
            continue;
        }
        if b[j..].starts_with(quote.close.as_bytes()) {
            j += quote.close.len();
            break;
        }
        if b[j] == b'\n' && !quote.multiline {
            break;
        }
        if b[j] == b'$' {
            let nested = match b.get(j + 1) {
                Some(b'{') if !shell => closing(b, j + 2, b'{', b'}', usize::MAX).map(|e| (j + 2, e)),
                Some(b'(') if shell => closing(b, j + 2, b'(', b')', 2_000).map(|e| (j + 2, e)),
                _ => None,
            };
            if let Some((inner, end)) = nested {
                // "${" and "}" belong to the string; "$(" and ")" in shells are punctuation.
                let (head, tail) = if shell { (j, end + 1) } else { (inner, end) };
                out.push(base + segment, base + head, Role::String);
                scan_at(lang, &s[inner..end], base + inner, out, depth + 1);
                segment = tail;
                j = end + 1;
                continue;
            }
            if shell {
                let mut k = j + 1;
                if b.get(k) == Some(&b'{') {
                    k = closing(b, k + 1, b'{', b'}', 200).map_or(j + 1, |e| e + 1);
                } else {
                    while k < b.len() && is_ident(b[k]) && b[k] < 0x80 {
                        k += 1;
                    }
                    if k == j + 1 && matches!(b.get(k), Some(b'@' | b'#' | b'?' | b'*' | b'!' | b'$')) {
                        k += 1;
                    }
                }
                if k > j + 1 {
                    out.push(base + segment, base + j, Role::String);
                    out.push(base + j, base + k, Role::Variable);
                    segment = k;
                    j = k;
                    continue;
                }
            }
        }
        j += 1;
    }
    let j = j.min(b.len());
    out.push(base + segment, base + j, Role::String);
    j
}

/// Whether `= (…) =>`, `= x =>` or `= function` follows a name ending before `k`.
fn assigns_function(b: &[u8], mut k: usize) -> bool {
    let skip = |mut k: usize| {
        while b.get(k).is_some_and(u8::is_ascii_whitespace) {
            k += 1;
        }
        k
    };
    if b.get(k) != Some(&b'=') || matches!(b.get(k + 1), Some(b'=' | b'>')) {
        return false;
    }
    k = skip(k + 1);
    if b[k..].starts_with(b"async ") {
        k = skip(k + 6);
    }
    if b[k..].starts_with(b"function") {
        return true;
    }
    if b.get(k) == Some(&b'(') {
        let Some(end) = closing(b, k + 1, b'(', b')', 400) else { return false };
        k = end + 1;
    } else {
        let start = k;
        while b.get(k).is_some_and(|&c| is_ident(c)) {
            k += 1;
        }
        if k == start {
            return false;
        }
    }
    b[skip(k)..].starts_with(b"=>")
}

/// End of a `/regex/flags` literal starting at `i`, if it is one.
fn regex_end(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    if matches!(b.get(j), Some(b' ' | b'=' | b'/' | b'*') | None) {
        return None;
    }
    let mut in_class = false;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 1,
            b'\n' => return None,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                j += 1;
                while b.get(j).is_some_and(u8::is_ascii_alphabetic) {
                    j += 1;
                }
                return Some(j);
            }
            _ => {}
        }
        j += 1;
    }
    None
}

pub(crate) fn scan(lang: &Lang, s: &str, base: usize, out: &mut Spans) {
    scan_at(lang, s, base, out, 0);
}

fn scan_at(lang: &Lang, s: &str, base: usize, out: &mut Spans, depth: u8) {
    use flag::*;
    let b = s.as_bytes();
    let has = |f: u32| lang.flags & f != 0;
    let words = Words::new(lang);
    let mut i = 0;
    // The previous significant byte and word, for regex detection and definition names.
    let mut prev: u8 = 0;
    let mut pending: Option<Role> = None;
    let mut line_blank = true;
    let mut prev_word = "";
    // The name after Swift's `import` is a module, not a type.
    let mut module_next = false;

    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line_blank = true;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let at_line_start = std::mem::replace(&mut line_blank, false);
        let rest = &b[i..];

        // A script's "#!" line, and PHP's opening and closing tags.
        if i == 0 && rest.starts_with(b"#!") && lang.names.starts_with("bash") {
            let j = line_end(b, i);
            out.push(base, base + j, Role::Meta);
            i = j;
            continue;
        }
        if lang.names == "php" && (rest.starts_with(b"<?php") || rest.starts_with(b"?>")) {
            let j = i + if rest[0] == b'<' { 5 } else { 2 };
            out.push(base + i, base + j, Role::Meta);
            i = j;
            continue;
        }

        if let Some((open, close)) = lang.block_comments.iter().find(|(o, _)| rest.starts_with(o.as_bytes())) {
            let mut depth = 1;
            let mut j = i + open.len();
            while j < b.len() && depth > 0 {
                if b[j..].starts_with(close.as_bytes()) {
                    depth -= 1;
                    j += close.len();
                } else if has(NESTED_COMMENTS) && b[j..].starts_with(open.as_bytes()) {
                    depth += 1;
                    j += open.len();
                } else {
                    j += 1;
                }
            }
            out.push(base + i, base + j, Role::Comment);
            i = j;
            continue;
        }
        if lang.line_comments.iter().any(|p| {
            rest.starts_with(p.as_bytes())
                // Word markers like "REM" need a word boundary.
                && !(p.ends_with(|c: char| c.is_ascii_alphabetic()) && b.get(i + p.len()).is_some_and(|&c| is_ident(c)))
        }) && (!has(COMMENT_NEEDS_SPACE) || i == 0 || b[i - 1].is_ascii_whitespace())
            && (!has(COMMENT_LINE_START) || at_line_start || c == b';' || c == b'/')
        {
            let j = line_end(b, i);
            out.push(base + i, base + j, Role::Comment);
            i = j;
            continue;
        }
        if has(HASH_ATTR) && (rest.starts_with(b"#[") || rest.starts_with(b"#![")) {
            let mut depth = 0;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'[' => depth += 1,
                    b']' => {
                        depth -= 1;
                        if depth == 0 {
                            j += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let mut segment = i;
            let mut k = i;
            while let Some(open) = b[k..j].iter().position(|&c| c == b'"').map(|p| k + p) {
                let end = quoted_end(&s[..j], open + 1, &q("\"", "\""));
                out.push(base + segment, base + open, Role::Meta);
                out.push(base + open, base + end, Role::String);
                segment = end;
                k = end;
            }
            out.push(base + segment, base + j, Role::Meta);
            i = j;
            continue;
        }
        if has(PREPROCESSOR) && c == b'#' && at_line_start {
            // The directive is meta; a quoted or <…> include path after it is a string.
            let end = line_end(b, i);
            let mut stop = i + 1;
            while stop < end
                && !matches!(b[stop], b'"' | b'<')
                && !b[stop..].starts_with(b"//")
                && !b[stop..].starts_with(b"/*")
            {
                stop += 1;
            }
            let include = s[i..stop].trim_start_matches('#').trim_start().starts_with("include")
                || s[i..stop].trim_start_matches('#').trim_start().starts_with("import");
            if include && stop < end && matches!(b[stop], b'"' | b'<') {
                out.push(base + i, base + stop, Role::Meta);
                let close = if b[stop] == b'<' { b'>' } else { b'"' };
                let j = b[stop + 1..end].iter().position(|&c| c == close).map_or(end, |p| stop + p + 2);
                out.push(base + stop, base + j, Role::String);
                i = j;
            } else {
                let comment = s[i..end].find("//").map_or(end, |p| i + p);
                out.push(base + i, base + comment, Role::Meta);
                i = comment;
            }
            continue;
        }
        if c == b'\'' && has(TICK_NAMES) {
            // 'a (lifetime / type variable) versus 'a' (character).
            let name_end = (i + 1..b.len()).find(|&j| !is_ident(b[j])).unwrap_or(b.len());
            if name_end > i + 1 && b.get(name_end) != Some(&b'\'') {
                out.push(base + i, base + name_end, Role::Meta);
                i = name_end;
                prev = b'a';
                continue;
            }
        }
        if let Some(quote) = lang.quotes.iter().find(|quote| rest.starts_with(quote.open.as_bytes())) {
            let templated = has(INTERPOLATE)
                && depth < MAX_DEPTH
                && (quote.open == "`" || (quote.open == "\"" && has(DOLLAR_VARS)));
            let j = if templated {
                interpolated(lang, s, i, quote, base, out, depth)
            } else {
                let j = quoted_end(s, i + quote.open.len(), quote);
                out.push(base + i, base + j, Role::String);
                j
            };
            i = j;
            prev = b'"';
            pending = None;
            continue;
        }
        if has(REGEX)
            && c == b'/'
            && matches!(
                prev,
                0 | b'('
                    | b','
                    | b'='
                    | b':'
                    | b'['
                    | b'!'
                    | b'&'
                    | b'|'
                    | b'?'
                    | b'{'
                    | b'}'
                    | b';'
                    | b'+'
                    | b'>'
                    | b'~'
                    | b'K'
            )
            && let Some(j) = regex_end(b, i)
        {
            out.push(base + i, base + j, Role::Regexp);
            i = j;
            prev = b'"';
            continue;
        }
        if has(DOLLAR_VARS) && c == b'$' {
            let mut j = i + 1;
            match b.get(j) {
                Some(b'{') => j = b[j..].iter().position(|&c| c == b'}' || c == b'\n').map_or(b.len(), |p| j + p + 1),
                Some(&d) if is_ident(d) => {
                    while j < b.len()
                        && (is_ident(b[j]) || (b[j] == b':' && b.get(j + 1).is_some_and(|&c| is_ident(c))))
                    {
                        j += 1;
                    }
                }
                Some(b'@' | b'#' | b'?' | b'*' | b'!' | b'$' | b'<' | b'^') => j += 1,
                _ => {}
            }
            if j > i + 1 {
                out.push(base + i, base + j, Role::Variable);
                i = j;
                prev = b'a';
                continue;
            }
        }
        if has(AT_META)
            && c == b'@'
            && b.get(i + 1).is_some_and(|&c| is_ident_start(c) || (c == b'@' && has(AT_VARIABLE)))
        {
            let mut j = i + 1;
            while has(AT_VARIABLE) && b.get(j) == Some(&b'@') {
                j += 1;
            }
            while j < b.len() && (is_ident(b[j]) || b[j] == b'.') {
                j += 1;
            }
            // Objective-C's @interface, @property and friends are keywords.
            // Swift's own attributes are lowercase; property wrappers are capitalized.
            let built_in = has(AT_KEYWORD) && b[i + 1].is_ascii_lowercase();
            let role = if built_in || words.get(&s[i..j]).is_some() {
                Role::Keyword
            } else if has(AT_VARIABLE) {
                Role::Variable
            } else {
                Role::Meta
            };
            out.push(base + i, base + j, role);
            i = j;
            prev = b'a';
            continue;
        }
        if has(SYMBOLS)
            && c == b':'
            && b.get(i + 1).is_some_and(|&c| is_ident_start(c))
            && !(i > 0 && (is_ident(b[i - 1]) || b[i - 1] == b':'))
        {
            let mut j = i + 1;
            while j < b.len() && (is_ident(b[j]) || matches!(b[j], b'?' | b'!') || (has(DASH_IDENT) && b[j] == b'-')) {
                j += 1;
            }
            out.push(base + i, base + j, Role::Number);
            i = j;
            prev = b'a';
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit) && !is_ident(prev)) {
            let j = number_end(b, i);
            out.push(base + i, base + j, Role::Number);
            i = j;
            prev = b'0';
            continue;
        }
        if is_ident_start(c) {
            let mut j = i + 1;
            while j < b.len()
                && (is_ident(b[j]) || (has(DASH_IDENT) && b[j] == b'-' && b.get(j + 1).is_some_and(|&c| is_ident(c))))
            {
                j += 1;
            }
            let word = &s[i..j];
            // Prefixed strings: r"…", f'…', b"…", L"…".
            if j - i <= 2
                && matches!(b.get(j), Some(b'"' | b'\''))
                && word.bytes().all(|c| b"rRbBfFuUL".contains(&c))
                && let Some(quote) = lang.quotes.iter().find(|quote| b[j..].starts_with(quote.open.as_bytes()))
            {
                let end = quoted_end(s, j + quote.open.len(), quote);
                out.push(base + i, base + end, Role::String);
                i = end;
                prev = b'"';
                continue;
            }
            // A property access (`a.type`) is never a keyword.
            let member = i > 0 && b[i - 1] == b'.' && !(i > 1 && b[i - 2] == b'.');
            let mut k = j;
            while k < b.len() && matches!(b[k], b' ' | b'\t') {
                k += 1;
            }
            let called = b.get(k) == Some(&b'(')
                || (b.get(j) == Some(&b'!') && matches!(b.get(j + 1), Some(b'(' | b'[' | b'{')));
            let class = if member { None } else { words.get(word) };
            let mut next_pending = None;
            let first_upper = word.starts_with(|c: char| c.is_ascii_uppercase());
            let shouting = word.len() > 1 && first_upper && !word.bytes().any(|c| c.is_ascii_lowercase());
            let key = has(PROPERTIES)
                && matches!(prev, b'{' | b',' | b';')
                && (b.get(k) == Some(&b':') || b[k..].starts_with(b"?:"));
            let declared = has(DEFINITIONS)
                && called
                && !member
                && if has(DOLLAR_VARS) {
                    b[k..].starts_with(b"()")
                } else {
                    matches!(prev, b'a' | b'K' | b'>' | b']')
                        && !matches!(prev_word, "return" | "new" | "else" | "throw" | "await" | "yield" | "case")
                };
            let module = std::mem::replace(&mut module_next, has(AT_KEYWORD) && word == "import");
            // `first(where:)`: a keyword used as an argument label is just a name.
            let after_name = (k..b.len()).find(|&n| !is_ident(b[n])).unwrap_or(b.len());
            let label = has(AT_KEYWORD)
                && matches!(prev, b'(' | b',')
                && (b.get(k) == Some(&b':') || (after_name > k && b.get(after_name) == Some(&b':')));
            let mut role = match class {
                _ if module || label => None,
                _ if key => Some(Role::Attribute),
                Some(Class::TypeIntro) => {
                    next_pending = Some(Role::Type);
                    Some(Role::Keyword)
                }
                Some(Class::FuncIntro) => {
                    next_pending = Some(Role::Function);
                    Some(Role::Keyword)
                }
                Some(Class::Role(r)) => {
                    // `let mut name`: the name still follows.
                    if word == "mut" {
                        next_pending = pending;
                    }
                    Some(r)
                }
                None if pending.is_some() => pending,
                None if has(PROPERTIES) && assigns_function(b, k) => Some(Role::Function),
                None if declared => Some(Role::Function),
                None if has(PROPERTIES) && member && !called => Some(Role::Attribute),
                None if has(LISP_CALLS) && prev == b'(' => Some(Role::Function),
                None if has(CONSTANTS) && shouting && !called => Some(Role::Variable),
                None if has(CAPS_TYPES) && first_upper => Some(Role::Type),
                None if has(CALLS) && called => Some(Role::Function),
                None => None,
            };
            if has(LET_VARIABLE) && word == "let" {
                next_pending = Some(Role::Variable);
            }
            if let Some(role) = role.take() {
                // Rust-style macros keep their "!".
                let end = if b.get(j) == Some(&b'!') && role == Role::Builtin { j + 1 } else { j };
                out.push(base + i, base + end, role);
                j = end;
                // "K" marks a keyword, after which `/` starts a regex (return /x/).
                prev = if role == Role::Keyword { b'K' } else { b'a' };
            } else {
                prev = b'a';
            }
            pending = next_pending;
            prev_word = word;
            i = j;
            continue;
        }
        if !matches!(c, b'<' | b'*' | b'&' | b'(') {
            pending = None;
        }
        prev = c;
        i += 1;
        while i < b.len() && !s.is_char_boundary(i) {
            i += 1;
        }
    }
}

/// Whether `word` appears in a space-separated list (for the other scanners).
pub(crate) fn listed(list: &str, word: &str) -> bool {
    in_list(list, word, true)
}
