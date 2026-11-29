//! HTML / XML (with embedded script and style) and the CSS family.

use super::code::{is_ident, line_end, number_end, q, quoted_end};
use super::{Role, Spans};

fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    b.get(from..)?.windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle)).map(|p| from + p)
}

fn name_end(b: &[u8], mut j: usize) -> usize {
    while j < b.len() && (is_ident(b[j]) || matches!(b[j], b'-' | b':' | b'.')) {
        j += 1;
    }
    j
}

pub(crate) fn markup(s: &str, base: usize, out: &mut Spans) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'<' if b[i..].starts_with(b"<!--") => {
                let j = find(b, i + 4, b"-->").map_or(b.len(), |p| p + 3);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b'<' if b[i..].starts_with(b"<![CDATA[") => {
                i = find(b, i + 9, b"]]>").map_or(b.len(), |p| p + 3);
            }
            b'<' if matches!(b.get(i + 1), Some(b'!' | b'?')) => {
                let j = find(b, i + 2, b">").map_or(b.len(), |p| p + 1);
                out.push(base + i, base + j, Role::Meta);
                i = j;
            }
            // Template tags: {{ … }}, {% … %}.
            b'<' if b.get(i + 1).is_some_and(|&c| c.is_ascii_alphabetic() || c == b'/' || c >= 0x80) => {
                let closing = b[i + 1] == b'/';
                let start = i + 1 + usize::from(closing);
                let end = name_end(b, start);
                out.push(base + i, base + start, Role::Bracket);
                out.push(base + start, base + end, Role::Tag);
                let tag = s[start..end].to_ascii_lowercase();
                let mut j = end;
                let mut self_closed = false;
                while j < b.len() {
                    match b[j] {
                        b'>' => {
                            let from = if j > end && b[j - 1] == b'/' {
                                self_closed = true;
                                j
                            } else {
                                j
                            };
                            out.push(base + from, base + j + 1, Role::Bracket);
                            j += 1;
                            break;
                        }
                        b'<' => break,
                        b'/' if b.get(j + 1) == Some(&b'>') => {
                            self_closed = true;
                            out.push(base + j, base + j + 2, Role::Bracket);
                            j += 2;
                            break;
                        }
                        b'"' | b'\'' => {
                            let quote = if b[j] == b'"' { q("\"", "\"") } else { q("'", "'") };
                            let quote = super::code::Quote { escapes: false, multiline: true, ..quote };
                            let k = quoted_end(s, j + 1, &quote);
                            out.push(base + j, base + k, Role::String);
                            j = k;
                        }
                        b'=' => {
                            j += 1;
                            while b.get(j).is_some_and(|c| c.is_ascii_whitespace()) {
                                j += 1;
                            }
                            if b.get(j).is_some_and(|&c| !matches!(c, b'"' | b'\'' | b'>' | b'<' | b'{')) {
                                let mut k = j;
                                while k < b.len() && !b[k].is_ascii_whitespace() && b[k] != b'>' {
                                    k += 1;
                                }
                                out.push(base + j, base + k, Role::String);
                                j = k;
                            }
                        }
                        c if is_ident(c) || matches!(c, b'-' | b':' | b'@' | b'#') => {
                            let mut k = j + 1;
                            while k < b.len() && !b[k].is_ascii_whitespace() && !matches!(b[k], b'=' | b'>' | b'/') {
                                k += 1;
                            }
                            while !s.is_char_boundary(k) {
                                k += 1;
                            }
                            out.push(base + j, base + k, Role::Attribute);
                            j = k;
                        }
                        _ => j += 1,
                    }
                }
                i = j;
                // Script and style bodies are highlighted in their own language.
                if !closing && !self_closed && matches!(tag.as_str(), "script" | "style") {
                    let close = format!("</{tag}");
                    let k = find(b, i, close.as_bytes()).unwrap_or(b.len());
                    let language = if tag == "style" { "css" } else { "javascript" };
                    super::run(&s[i..k], language, base + i, out);
                    i = k;
                }
            }
            b'&' => {
                let mut j = i + 1;
                while j < b.len() && j - i < 12 && (b[j].is_ascii_alphanumeric() || b[j] == b'#') {
                    j += 1;
                }
                if b.get(j) == Some(&b';') && j > i + 1 {
                    out.push(base + i, base + j + 1, Role::Number);
                    i = j + 1;
                } else {
                    i += 1;
                }
            }
            b'{' if matches!(b.get(i + 1), Some(b'{' | b'%' | b'#')) => {
                let (close, role): (&[u8], Role) = match b[i + 1] {
                    b'{' => (b"}}", Role::Variable),
                    b'%' => (b"%}", Role::Keyword),
                    _ => (b"#}", Role::Comment),
                };
                match find(b, i + 2, close) {
                    Some(p) => {
                        out.push(base + i, base + p + 2, role);
                        i = p + 2;
                    }
                    None => i += 2,
                }
            }
            _ => i += 1,
        }
    }
}

/// CSS, SCSS and Less.
pub(crate) fn css(s: &str, base: usize, out: &mut Spans) {
    let b = s.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    // True after "name:" inside a block, until ";" or a brace.
    let mut in_value = false;
    let word_end = |mut j: usize| {
        while j < b.len() && (is_ident(b[j]) || b[j] == b'-') {
            j += 1;
        }
        j
    };
    while i < b.len() {
        let c = b[i];
        match c {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let j = find(b, i + 2, b"*/").map_or(b.len(), |p| p + 2);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            // `//` comments (SCSS, Less), but not the one in `url(http://…)`.
            b'/' if b.get(i + 1) == Some(&b'/') && (i == 0 || b[i - 1].is_ascii_whitespace()) => {
                let j = line_end(b, i);
                out.push(base + i, base + j, Role::Comment);
                i = j;
            }
            b'"' | b'\'' => {
                let quote = if c == b'"' { q("\"", "\"") } else { q("'", "'") };
                let j = quoted_end(s, i + 1, &quote);
                out.push(base + i, base + j, Role::String);
                i = j;
            }
            b'{' => {
                depth += 1;
                in_value = false;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                in_value = false;
                i += 1;
            }
            b';' => {
                in_value = false;
                i += 1;
            }
            b'@' => {
                let j = word_end(i + 1);
                // Less variables look like at-rules; real at-rules are a short list.
                let known = super::code::listed(
                    "media import font-face keyframes supports charset namespace page layer container include mixin function return if else for each while extend use forward property -webkit-keyframes",
                    &s[i + 1..j],
                );
                out.push(base + i, base + j.max(i + 1), if known { Role::Keyword } else { Role::Variable });
                i = j.max(i + 1);
            }
            b'$' => {
                let j = word_end(i + 1);
                out.push(base + i, base + j, Role::Variable);
                i = j.max(i + 1);
            }
            b'!' => {
                let j = word_end(i + 1);
                out.push(base + i, base + j, Role::Meta);
                i = j.max(i + 1);
            }
            b'#' if in_value => {
                let j = word_end(i + 1);
                out.push(base + i, base + j, Role::Number);
                i = j.max(i + 1);
            }
            b'#' | b'.'
                if !in_value && b.get(i + 1).is_some_and(|&c| is_ident(c) && !c.is_ascii_digit() || c == b'-') =>
            {
                let j = word_end(i + 1);
                out.push(base + i, base + j, Role::Tag);
                i = j;
            }
            b':' if !in_value => {
                // Inside a block "name: value"; otherwise a pseudo-class or pseudo-element.
                let start = if b.get(i + 1) == Some(&b':') { i + 2 } else { i + 1 };
                let j = word_end(start);
                if j > start {
                    out.push(base + i, base + j, Role::Attribute);
                    i = j;
                } else {
                    i += 1;
                }
            }
            _ if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) => {
                let mut j = number_end(b, i);
                if b.get(j) == Some(&b'%') {
                    j += 1;
                }
                out.push(base + i, base + j, Role::Number);
                i = j;
            }
            _ if is_ident(c) || c == b'-' => {
                let mut j = word_end(i);
                while !s.is_char_boundary(j) {
                    j += 1;
                }
                let mut k = j;
                while b.get(k).is_some_and(|&c| c == b' ' || c == b'\t') {
                    k += 1;
                }
                // "name:" is a property when no "{" follows before the declaration ends.
                let declaration = depth > 0
                    && !in_value
                    && b.get(k) == Some(&b':')
                    && b[k + 1..].iter().find(|&&c| matches!(c, b'{' | b';' | b'}')) != Some(&b'{');
                if declaration {
                    out.push(base + i, base + j, Role::Attribute);
                    in_value = true;
                    i = k + 1;
                } else if b.get(j) == Some(&b'(') {
                    out.push(base + i, base + j, Role::Builtin);
                    i = j;
                } else {
                    if !in_value && !matches!(&s[i..j], "and" | "not" | "or" | "only" | "from" | "to") {
                        out.push(base + i, base + j, Role::Keyword);
                    }
                    i = j;
                }
            }
            _ => i += 1,
        }
    }
}
