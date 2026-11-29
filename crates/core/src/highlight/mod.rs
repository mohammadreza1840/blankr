//! A small, dependency-free syntax highlighter.
//!
//! It makes one pass over the text and only *describes* it: tokens say which ranges to
//! color, the text itself is never changed. Curly-brace and scripting languages share one
//! table-driven scanner (`code` + `languages`); formats with their own shape (markup, CSS,
//! data files, Markdown, diffs) have small dedicated scanners.

mod code;
mod data;
mod detect;
mod languages;
mod markup;

pub use detect::detect;

/// What a colored range is. Themes map each role to a color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Keyword,
    String,
    Comment,
    Number,
    Function,
    Type,
    Builtin,
    Variable,
    Attribute,
    Tag,
    Regexp,
    Meta,
    Operator,
    Bracket,
    Heading,
    Emphasis,
    Strong,
    Link,
    Addition,
    Deletion,
}

impl Role {
    /// The CSS class used inside rendered Markdown code blocks.
    pub fn css_class(self) -> &'static str {
        match self {
            Role::Keyword => "hljs-keyword",
            Role::String => "hljs-string",
            Role::Comment => "hljs-comment",
            Role::Number => "hljs-number",
            Role::Function => "hljs-title",
            Role::Type => "hljs-type",
            Role::Builtin => "hljs-built_in",
            Role::Variable => "hljs-variable",
            Role::Attribute => "hljs-attr",
            Role::Tag => "hljs-name",
            Role::Regexp => "hljs-regexp",
            Role::Meta => "hljs-meta",
            Role::Operator => "hljs-operator",
            Role::Bracket => "hljs-punctuation",
            Role::Heading => "hljs-section",
            Role::Emphasis => "hljs-emphasis",
            Role::Strong => "hljs-strong",
            Role::Link => "hljs-link",
            Role::Addition => "hljs-addition",
            Role::Deletion => "hljs-deletion",
        }
    }
}

/// A colored span. `start` and `len` count UTF-16 code units, as native text controls do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub len: usize,
    pub role: Role,
}

/// Past this many bytes, files are shown monospaced but uncolored so they open instantly.
pub const MAX_HIGHLIGHT_BYTES: usize = 2_000_000;

/// Colored byte ranges, in order and never overlapping.
#[derive(Default)]
pub(crate) struct Spans(Vec<(usize, usize, Role)>);

impl Spans {
    pub(crate) fn push(&mut self, start: usize, end: usize, role: Role) {
        if end <= start {
            return;
        }
        if let Some(last) = self.0.last_mut() {
            debug_assert!(start >= last.1, "overlapping highlight spans");
            if last.1 == start && last.2 == role {
                last.1 = end;
                return;
            }
        }
        self.0.push((start, end, role));
    }
}

#[derive(Clone, Copy)]
enum Scanner {
    Code(&'static code::Lang),
    Markup,
    Css,
    Json,
    Yaml,
    Ini,
    Properties,
    Markdown,
    Diff,
    Latex,
}

fn scanner(language: &str) -> Option<Scanner> {
    Some(match language {
        "xml" | "html" | "handlebars" | "twig" | "django" | "php-template" => Scanner::Markup,
        "css" | "scss" | "less" => Scanner::Css,
        "json" => Scanner::Json,
        "yaml" | "yml" => Scanner::Yaml,
        "ini" | "toml" => Scanner::Ini,
        "properties" => Scanner::Properties,
        "markdown" | "md" => Scanner::Markdown,
        "diff" | "patch" => Scanner::Diff,
        "latex" | "tex" => Scanner::Latex,
        other => Scanner::Code(languages::find(other)?),
    })
}

pub fn supports(language: &str) -> bool {
    scanner(language).is_some()
}

/// Markup-like languages where coloring `*`, `#`, `<` etc. would be noise.
fn wants_operator_pass(language: &str) -> bool {
    !matches!(
        language,
        "markdown"
            | "md"
            | "latex"
            | "tex"
            | "xml"
            | "html"
            | "diff"
            | "patch"
            | "http"
            | "properties"
            | "ini"
            | "toml"
            | "css"
            | "scss"
            | "less"
            | "yaml"
            | "yml"
    )
}

pub(crate) fn run(s: &str, language: &str, base: usize, out: &mut Spans) -> bool {
    let Some(scanner) = scanner(language) else { return false };
    match scanner {
        Scanner::Code(lang) => code::scan(lang, s, base, out),
        Scanner::Markup => markup::markup(s, base, out),
        Scanner::Css => markup::css(s, base, out),
        Scanner::Json => data::json(s, base, out),
        Scanner::Yaml => data::yaml(s, base, out),
        Scanner::Ini => data::ini(s, base, out),
        Scanner::Properties => data::properties(s, base, out),
        Scanner::Markdown => data::markdown(s, base, out),
        Scanner::Diff => data::diff(s, base, out),
        Scanner::Latex => data::latex(s, base, out),
    }
    true
}

fn byte_spans(text: &str, language: &str) -> Option<Vec<(usize, usize, Role)>> {
    if language == "plaintext" || text.len() > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    let mut spans = Spans::default();
    if !run(text, language, 0, &mut spans) {
        return None;
    }
    Some(if wants_operator_pass(language) { with_operators_and_brackets(text, language, spans.0) } else { spans.0 })
}

/// Colors `text` as `language`; `None` when there is nothing to color.
pub fn highlight(text: &str, language: &str) -> Option<Vec<Token>> {
    let spans = byte_spans(text, language)?;
    // Convert byte offsets to UTF-16 offsets in one forward walk.
    let mut byte = 0;
    let mut unit = 0;
    let mut advance = |to: usize| {
        unit += crate::text::utf16_len(&text[byte..to]);
        byte = to;
        unit
    };
    Some(
        spans
            .into_iter()
            .map(|(a, b, role)| {
                let start = advance(a);
                Token { start, len: advance(b) - start, role }
            })
            .collect(),
    )
}

/// `code` as escaped HTML with highlight classes, for Markdown code blocks.
pub fn highlight_html(code: &str, language: &str) -> String {
    use crate::text::escape_html;
    let Some(spans) = byte_spans(code, language) else { return escape_html(code) };
    let mut out = String::with_capacity(code.len() * 2);
    let mut at = 0;
    for (a, b, role) in spans {
        out.push_str(&escape_html(&code[at..a]));
        out.push_str("<span class=\"");
        out.push_str(role.css_class());
        out.push_str("\">");
        out.push_str(&escape_html(&code[a..b]));
        out.push_str("</span>");
        at = b;
    }
    out.push_str(&escape_html(&code[at..]));
    out
}

/// Most operators and brackets are not tokens of any grammar; color them in the gaps
/// between tokens (never inside strings or comments, which are already tokens).
fn with_operators_and_brackets(
    text: &str,
    language: &str,
    spans: Vec<(usize, usize, Role)>,
) -> Vec<(usize, usize, Role)> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(spans.len() * 2);
    let word_before = |i: usize| text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
    let word_after = |i: usize| text[i..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_');
    let is_operator = |c: u8| b"+-*/%=<>!&|^~?:".contains(&c);
    let scan_gap = |from: usize, to: usize, out: &mut Vec<(usize, usize, Role)>| {
        let mut k = from;
        while k < to {
            let c = b[k];
            // A hyphen inside a word ("ubuntu-latest", "build-dmg") is part of the name.
            if c == b'-' && word_before(k) && word_after(k + 1) {
                k += 1;
            } else if b"()[]{}".contains(&c) {
                out.push((k, k + 1, Role::Bracket));
                k += 1;
            } else if is_operator(c) {
                let mut m = k + 1;
                while m < to && is_operator(b[m]) {
                    m += 1;
                }
                // Rust's return arrow is punctuation.
                let arrow = language == "rust" && &b[k..m] == b"->";
                out.push((k, m, if arrow { Role::Bracket } else { Role::Operator }));
                k = m;
            } else {
                k += 1;
            }
        }
    };
    let mut cursor = 0;
    for span in spans {
        scan_gap(cursor, span.0, &mut out);
        cursor = span.1;
        out.push(span);
    }
    scan_gap(cursor, text.len(), &mut out);
    out
}

#[cfg(test)]
mod tests;
