//! Data and text formats: JSON, YAML, TOML/INI, properties, Markdown, diff and LaTeX.

use super::code::{is_ident, line_end, listed, number_end, q, quoted_end, raw};
use super::{Role, Spans};

/// Each line with the byte offset it starts at, newline excluded.
fn lines(s: &str) -> impl Iterator<Item = (usize, &str)> {
    s.split_inclusive('\n').scan(0, |at, l| {
        let start = *at;
        *at += l.len();
        Some((start, l.trim_end_matches(['\n', '\r'])))
    })
}

fn is_number(word: &str) -> bool {
    let w = word.strip_prefix(['-', '+']).unwrap_or(word);
    w.starts_with(|c: char| c.is_ascii_digit()) && number_end(w.as_bytes(), 0) == w.len()
}

pub(crate) fn json(s: &str, base: usize, out: &mut Spans) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let j = line_end(b, i);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let j = s[i + 2..].find("*/").map_or(b.len(), |p| i + p + 4);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b'"' | b'\'' => {
                let j = quoted_end(s, i + 1, &if c == b'"' { q("\"", "\"") } else { q("'", "'") });
                let key = s[j..].trim_start().starts_with(':');
                out.push(base + i, base + j, if key { Role::Attribute } else { Role::String });
                i = j;
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                out.push(base + i, base + i + 1, Role::Bracket);
                i += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = if c == b'-' { i + 1 } else { i };
                if b.get(start).is_some_and(u8::is_ascii_digit) {
                    let j = number_end(b, start);
                    out.push(base + i, base + j, Role::Number);
                    i = j;
                } else {
                    i += 1;
                }
            }
            _ if c.is_ascii_alphabetic() => {
                let mut j = i;
                while j < b.len() && is_ident(b[j]) {
                    j += 1;
                }
                if matches!(&s[i..j], "true" | "false" | "null") {
                    out.push(base + i, base + j, Role::Number);
                }
                i = j;
                while !s.is_char_boundary(i) {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
}

/// A scalar or flow collection to the right of a key.
fn yaml_value(s: &str, from: usize, to: usize, base: usize, out: &mut Spans) {
    let b = s.as_bytes();
    let mut i = from;
    let mut flow = 0;
    while i < to {
        let c = b[i];
        if c.is_ascii_whitespace() || c == b',' {
            i += 1;
        } else if c == b'#' && (i == 0 || b[i - 1].is_ascii_whitespace()) {
            out.push(base + i, base + to, Role::Comment);
            return;
        } else if matches!(c, b'[' | b'{') {
            flow += 1;
            i += 1;
        } else if matches!(c, b']' | b'}') {
            flow -= 1;
            i += 1;
        } else if matches!(c, b'"' | b'\'') {
            let quote = if c == b'"' { q("\"", "\"") } else { raw("'", "'") };
            let j = quoted_end(&s[..to], i + 1, &quote);
            out.push(base + i, base + j, Role::String);
            i = j;
        } else if matches!(c, b'&' | b'*' | b'!') {
            let mut j = i + 1;
            while j < to && !b[j].is_ascii_whitespace() && !matches!(b[j], b',' | b']' | b'}') {
                j += 1;
            }
            out.push(base + i, base + j, Role::Meta);
            i = j;
        } else if matches!(c, b'|' | b'>') {
            i += 1;
        } else {
            let mut j = i;
            while j < to
                && !(flow > 0 && matches!(b[j], b',' | b']' | b'}' | b':'))
                && !(b[j] == b'#' && b[j - 1].is_ascii_whitespace())
            {
                j += 1;
            }
            let word = s[i..j].trim_end();
            let end = i + word.len();
            let literal = is_number(word) || listed("true false null yes no on off ~", word);
            let role = if literal { Role::Number } else { Role::String };
            out.push(base + i, base + end, role);
            i = j.max(i + 1);
        }
    }
}

pub(crate) fn yaml(s: &str, base: usize, out: &mut Spans) {
    // Indentation of the key that opened a "|" or ">" block, while inside it.
    let mut block: Option<usize> = None;
    for (start, line) in lines(s) {
        let indent = line.len() - line.trim_start().len();
        let body = line.trim_start();
        if let Some(depth) = block {
            if body.is_empty() {
                continue;
            }
            if indent > depth {
                out.push(base + start + indent, base + start + line.len(), Role::String);
                continue;
            }
            block = None;
        }
        let end = start + line.len();
        let mut at = start + indent;
        if body.starts_with('#') {
            out.push(base + at, base + end, Role::Comment);
            continue;
        }
        if body == "---" || body == "..." || body.starts_with("%") {
            out.push(base + at, base + end, Role::Meta);
            continue;
        }
        let mut rest = body;
        while rest == "-" || rest.starts_with("- ") {
            out.push(base + at, base + at + 1, Role::Keyword);
            let skipped = rest.len() - rest[1..].trim_start().len();
            rest = &rest[skipped..];
            at += skipped;
        }
        // "key:" followed by a space or the end of the line.
        let key = if rest.starts_with(['"', '\'']) {
            let close = rest[1..].find(&rest[..1]).map(|p| p + 2);
            close.filter(|&c| rest[c..].trim_start().starts_with(':'))
        } else {
            rest.char_indices()
                .find(|&(i, c)| c == ':' && rest[i + 1..].chars().next().is_none_or(char::is_whitespace))
                .map(|(i, _)| i)
                .filter(|&i| !rest[..i].contains(['[', '{', '#']))
        };
        if let Some(len) = key {
            let colon = at + len + rest[len..].find(':').unwrap_or(0) + 1;
            out.push(base + at, base + colon, Role::Attribute);
            at = colon;
            let value = s[at..end].trim();
            if value.starts_with(['|', '>']) {
                block = Some(indent);
            }
        }
        yaml_value(s, at, end, base, out);
    }
}

/// TOML and INI.
pub(crate) fn ini(s: &str, base: usize, out: &mut Spans) {
    let b = s.as_bytes();
    let mut i = 0;
    let mut line_start = true;
    let mut expecting_key = true;
    let mut array_depth = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line_start = true;
            expecting_key = array_depth == 0;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let first = std::mem::replace(&mut line_start, false);
        match c {
            b'#' => {
                let j = line_end(b, i);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b';' if first => {
                let j = line_end(b, i);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b'[' if first && array_depth == 0 => {
                let end = line_end(b, i);
                let j = s[i..end].rfind(']').map_or(end, |p| i + p + 1);
                out.push(base + i, base + j, Role::Heading);
                i = j;
            }
            _ if expecting_key => {
                let end = line_end(b, i);
                match s[i..end].find(['=', ':']) {
                    Some(p) => {
                        let key = s[i..i + p].trim_end();
                        out.push(base + i, base + i + key.len(), Role::Attribute);
                        i += p + 1;
                        expecting_key = false;
                    }
                    None => i = end,
                }
            }
            b'"' | b'\'' => {
                let triple = b[i..].starts_with(&[c, c, c]);
                let quote = match (c, triple) {
                    (b'"', true) => super::code::qm("\"\"\"", "\"\"\""),
                    (b'"', false) => q("\"", "\""),
                    (_, true) => raw("'''", "'''"),
                    (_, false) => q("'", "'"),
                };
                let j = quoted_end(s, i + quote.open.len(), &quote);
                out.push(base + i, base + j, Role::String);
                i = j;
            }
            b'[' => {
                array_depth += 1;
                i += 1;
            }
            b']' => {
                array_depth -= 1;
                i += 1;
            }
            b'{' => {
                array_depth += 1;
                expecting_key = true;
                i += 1;
            }
            b'}' => {
                array_depth -= 1;
                i += 1;
            }
            b',' => {
                // Inside an inline table the next item is another key.
                expecting_key =
                    array_depth > 0 && s[i + 1..].split(['\n', '}', ',']).next().is_some_and(|t| t.contains('='));
                i += 1;
            }
            b'$' => {
                let mut j = i + 1;
                while j < b.len() && (is_ident(b[j]) || matches!(b[j], b'{' | b'}')) {
                    j += 1;
                }
                out.push(base + i, base + j, Role::Variable);
                i = j;
            }
            _ => {
                let mut j = i;
                while j < b.len() && !matches!(b[j], b'\n' | b',' | b']' | b'}' | b'#') {
                    j += 1;
                }
                let word = s[i..j].trim_end();
                // Dates and times are numbers too.
                let numeric =
                    word.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+') && !word.contains(' ');
                if numeric || listed("true false yes no on off", word) {
                    out.push(base + i, base + i + word.len(), Role::Number);
                }
                i = j.max(i + 1);
                while !s.is_char_boundary(i) {
                    i += 1;
                }
            }
        }
    }
}

pub(crate) fn properties(s: &str, base: usize, out: &mut Spans) {
    let mut continued = false;
    for (start, line) in lines(s) {
        let body = line.trim_start();
        let at = start + line.len() - body.len();
        let end = start + line.len();
        let was_continued = std::mem::replace(&mut continued, body.ends_with('\\'));
        if was_continued {
            out.push(base + at, base + end, Role::String);
        } else if body.starts_with(['#', '!']) {
            out.push(base + at, base + end, Role::Comment);
            continued = false;
        } else if !body.is_empty() {
            let split = body.find(['=', ':', ' ', '\t']).unwrap_or(body.len());
            out.push(base + at, base + at + split, Role::Attribute);
            let value = body[split..].trim_start_matches(['=', ':', ' ', '\t']);
            out.push(base + end - value.len(), base + end, Role::String);
        }
    }
}

/// Inline Markdown on one line: code, emphasis and links.
fn markdown_inline(line: &str, offset: usize, out: &mut Spans) {
    let b = line.as_bytes();
    let mut i = 0;
    let closer = |from: usize, delim: &str| line.get(from..).and_then(|r| r.find(delim)).map(|p| from + p);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'`' => {
                let n = b[i..].iter().take_while(|&&c| c == b'`').count();
                match closer(i + n, &line[i..i + n]) {
                    Some(p) => {
                        out.push(offset + i, offset + p + n, Role::String);
                        i = p + n;
                    }
                    None => i += n,
                }
            }
            c @ (b'*' | b'_') => {
                let strong = b.get(i + 1) == Some(&c);
                let n = if strong { 2 } else { 1 };
                let opens = b.get(i + n).is_some_and(|c| !c.is_ascii_whitespace())
                    && !(c == b'_' && i > 0 && is_ident(b[i - 1]));
                let delim = &line[i..i + n];
                // Emphasis around a link leaves the link to be colored.
                let found = closer(i + n + 1, delim).filter(|&p| opens && !line[i..p].contains("]("));
                match found {
                    Some(p) if !(c == b'_' && b.get(p + n).is_some_and(|&c| is_ident(c))) => {
                        out.push(offset + i, offset + p + n, if strong { Role::Strong } else { Role::Emphasis });
                        i = p + n;
                    }
                    _ => i += n,
                }
            }
            b'[' => {
                // [text](url) or [text][ref]
                if let Some(close) = closer(i + 1, "]") {
                    let next = b.get(close + 1);
                    if matches!(next, Some(b'(' | b'[')) {
                        let end_char = if next == Some(&b'(') { ")" } else { "]" };
                        if let Some(end) = closer(close + 2, end_char) {
                            out.push(offset + i + 1, offset + close, Role::String);
                            out.push(offset + close + 2, offset + end, Role::Link);
                            i = end + 1;
                            continue;
                        }
                    }
                }
                i += 1;
            }
            // The outer link of a linked image: [![alt](src)](url).
            b']' if b.get(i + 1) == Some(&b'(') => match closer(i + 2, ")") {
                Some(p) => {
                    out.push(offset + i + 2, offset + p, Role::Link);
                    i = p + 1;
                }
                None => i += 1,
            },
            b'<' => match closer(i + 1, ">") {
                Some(p) if !line[i + 1..p].contains(' ') && p > i + 1 => {
                    out.push(offset + i, offset + p + 1, Role::Tag);
                    i = p + 1;
                }
                _ => i += 1,
            },
            _ => i += 1,
        }
        while i < b.len() && !line.is_char_boundary(i) {
            i += 1;
        }
    }
}

pub(crate) fn markdown(s: &str, base: usize, out: &mut Spans) {
    // The fence marker while inside a fenced code block.
    let mut fence: Option<String> = None;
    // Whether the line above is text, which "---" or "===" would turn into a heading.
    let mut after_text = false;
    for (start, line) in lines(s) {
        let body = line.trim_start();
        let underlines = std::mem::replace(&mut after_text, !body.is_empty());
        let at = base + start + line.len() - body.len();
        let end = base + start + line.len();
        if let Some(marker) = &fence {
            out.push(base + start, end, Role::String);
            if body.starts_with(marker.as_str()) {
                fence = None;
            }
            continue;
        }
        if body.starts_with("```") || body.starts_with("~~~") {
            let c = body.chars().next().unwrap_or('`');
            fence = Some(body.chars().take_while(|&x| x == c).collect());
            out.push(at, end, Role::String);
        } else if body.starts_with('#') && body.trim_start_matches('#').starts_with([' ', '\t']) {
            out.push(at, end, Role::Heading);
        } else if body.starts_with('>') {
            out.push(at, end, Role::Comment);
        } else if line.len() - body.len() >= 4 && !body.starts_with(['-', '*', '+']) {
            out.push(base + start, end, Role::String);
        } else {
            let rule = underlines && ['-', '='].iter().any(|&r| body.starts_with(r) && body.chars().all(|c| c == r));
            if rule {
                out.push(at, end, Role::Heading);
                continue;
            }
            if body.len() >= 3 && ['-', '*', '_'].iter().any(|&r| body.chars().all(|c| c == r || c == ' ')) {
                continue;
            }
            let digits = body.bytes().take_while(u8::is_ascii_digit).count();
            let bullet = if body.starts_with("- ") || body.starts_with("* ") || body.starts_with("+ ") {
                1
            } else if digits > 0 && (body[digits..].starts_with(". ") || body[digits..].starts_with(") ")) {
                digits + 1
            } else {
                0
            };
            out.push(at, at + bullet, Role::Keyword);
            markdown_inline(&body[bullet..], at + bullet, out);
        }
    }
}

pub(crate) fn diff(s: &str, base: usize, out: &mut Spans) {
    for (start, line) in lines(s) {
        let role = if line.starts_with("+++")
            || line.starts_with("---")
            || line.starts_with("diff ")
            || line.starts_with("index ")
            || line.starts_with("===")
            || line.starts_with("***")
        {
            Role::Comment
        } else if line.starts_with("@@") {
            Role::Meta
        } else if line.starts_with(['+', '>', '!']) {
            Role::Addition
        } else if line.starts_with(['-', '<']) {
            Role::Deletion
        } else {
            continue;
        };
        out.push(base + start, base + start + line.len(), role);
    }
}

pub(crate) fn latex(s: &str, base: usize, out: &mut Spans) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let j = line_end(b, i);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b'\\' => {
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'@') {
                    j += 1;
                }
                if j == i + 1 {
                    j += 1;
                    while j < b.len() && !s.is_char_boundary(j) {
                        j += 1;
                    }
                }
                out.push(base + i, base + j.min(b.len()), Role::Keyword);
                i = j;
            }
            b'$' => {
                let n = if b.get(i + 1) == Some(&b'$') { 2 } else { 1 };
                match s[i + n..].find(&s[i..i + n]) {
                    Some(p) => {
                        out.push(base + i, base + i + p + 2 * n, Role::String);
                        i += p + 2 * n;
                    }
                    None => i += n,
                }
            }
            b'#' | b'&' => {
                out.push(base + i, base + i + 1, Role::Variable);
                i += 1;
            }
            _ => i += 1,
        }
    }
}
