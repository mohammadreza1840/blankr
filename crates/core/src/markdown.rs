//! Rendered Markdown. The page is produced ahead of time and shown in the system web view
//! with JavaScript off and a strict content policy: a document can show text, images and
//! styling, but nothing in it can execute.

use std::path::{Path, PathBuf};

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, TextMergeStream, html};

use crate::highlight::highlight_html;
use crate::text::escape_html;

/// Images next to a document are embedded up to this size.
const MAX_IMAGE_BYTES: u64 = 20_000_000;

/// The HTML body for a Markdown document.
pub fn render(source: &str) -> String {
    let (front, source) = split_front_matter(source);
    let mut out = String::with_capacity(source.len() * 3 / 2);
    if let Some(front) = front {
        out.push_str("<pre class=\"front-matter\"><code class=\"hljs\">");
        out.push_str(&highlight_html(front, "yaml"));
        out.push_str("</code></pre>\n");
    }
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Event> = TextMergeStream::new(Parser::new_ext(source, options)).collect();
    html::push_html(&mut out, transform(events).into_iter());
    out
}

/// `---` YAML front matter at the very start of the file.
fn split_front_matter(source: &str) -> (Option<&str>, &str) {
    let Some(rest) = source.strip_prefix("---\n").or_else(|| source.strip_prefix("---\r\n")) else {
        return (None, source);
    };
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if at > 0 && line.trim_end_matches(['\n', '\r', ' ', '\t']) == "---" {
            let front = rest[..at].trim_end_matches(['\n', '\r']);
            return (Some(front), &rest[at + line.len()..]);
        }
        at += line.len();
    }
    (None, source)
}

/// Heading anchors, as GitHub-style links expect them.
fn slug(text: &str) -> String {
    let kept: String = text
        .to_lowercase()
        .trim()
        .chars()
        .filter(|&c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c.is_whitespace())
        .collect();
    let mut out = String::new();
    let mut gap = false;
    for c in kept.chars() {
        if c.is_whitespace() {
            gap = true;
        } else {
            if std::mem::take(&mut gap) {
                out.push('-');
            }
            out.push(c);
        }
    }
    if gap {
        out.push('-');
    }
    out
}

/// Highlights code blocks, adds heading ids and turns bare addresses into links.
fn transform(events: Vec<Event>) -> Vec<Event> {
    let mut out = Vec::with_capacity(events.len());
    // Inside a link or image, bare addresses stay as text.
    let mut link_depth = 0usize;
    let mut code: Option<(String, String)> = None;
    // The index in `out` of the open heading, and its plain text.
    let mut heading: Option<(usize, String)> = None;

    for event in events {
        if let Some((_, text)) = &mut code {
            match event {
                Event::Text(t) => text.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, text) = code.take().unwrap_or_default();
                    let label = if lang.is_empty() {
                        String::new()
                    } else {
                        format!("<span class=\"lang\">{}</span>", escape_html(&lang))
                    };
                    let body = highlight_html(&text, &language_alias(&lang));
                    out.push(Event::Html(format!("<pre>{label}<code class=\"hljs\">{body}</code></pre>\n").into()));
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match &kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_lowercase(),
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((lang, String::new()));
                continue;
            }
            Event::Start(Tag::Heading { .. }) => heading = Some((out.len(), String::new())),
            Event::End(TagEnd::Heading(_)) => {
                if let Some((at, text)) = heading.take()
                    && let Some(Event::Start(Tag::Heading { id, .. })) = out.get_mut(at)
                    && id.is_none()
                {
                    *id = Some(CowStr::from(slug(&text)));
                }
            }
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => link_depth += 1,
            Event::End(TagEnd::Link | TagEnd::Image) => link_depth = link_depth.saturating_sub(1),
            Event::InlineHtml(ref h) => {
                let h = h.to_ascii_lowercase();
                if h.starts_with("<a ") || h == "<a>" {
                    link_depth += 1;
                } else if h.starts_with("</a") {
                    link_depth = link_depth.saturating_sub(1);
                }
            }
            Event::Code(ref t) => {
                if let Some((_, text)) = &mut heading {
                    text.push_str(t);
                }
            }
            Event::Text(t) => {
                if let Some((_, text)) = &mut heading {
                    text.push_str(&t);
                }
                match (link_depth == 0).then(|| linkify(&t)).flatten() {
                    Some(linked) => out.push(Event::InlineHtml(linked.into())),
                    None => out.push(Event::Text(t)),
                }
                continue;
            }
            _ => {}
        }
        out.push(event);
    }
    out
}

/// Fence names people commonly write that differ from the language id.
fn language_alias(lang: &str) -> std::borrow::Cow<'_, str> {
    if crate::highlight::supports(lang) {
        return lang.into();
    }
    match lang {
        "sh" | "zsh" | "shell" | "console" => "bash",
        "jsx" | "mjs" | "cjs" => "javascript",
        "tsx" => "typescript",
        "svg" | "plist" | "vue" => "xml",
        "jsonc" | "json5" => "json",
        "h" => "c",
        other => crate::kind::language_for_extension(other).unwrap_or(other),
    }
    .into()
}

/// HTML for `text` with web and email addresses linked, or `None` when it has neither.
fn linkify(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < b.len() {
        let boundary = i == 0 || b[i - 1].is_ascii_whitespace() || matches!(b[i - 1], b'(' | b'*' | b'_' | b'~');
        let rest = &b[i..];
        let url = boundary
            .then(|| {
                ["https://", "http://", "www."]
                    .iter()
                    .find(|p| rest.len() > p.len() && rest[..p.len()].eq_ignore_ascii_case(p.as_bytes()))
            })
            .flatten();
        let found = if let Some(prefix) = url {
            let end = url_end(text, i);
            (end > i + prefix.len()).then(|| {
                let shown = &text[i..end];
                let href = if prefix.starts_with("www") { format!("http://{shown}") } else { shown.to_owned() };
                (i, end, href)
            })
        } else if b[i] == b'@' {
            email_around(b, i, copied).map(|(s, e)| (s, e, format!("mailto:{}", &text[s..e])))
        } else {
            None
        };
        match found {
            Some((start, end, href)) => {
                out.push_str(&escape_html(&text[copied..start]));
                out.push_str(&format!("<a href=\"{}\">{}</a>", escape_html(&href), escape_html(&text[start..end])));
                copied = end;
                i = end;
            }
            None => i += 1,
        }
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&escape_html(&text[copied..]));
    Some(out)
}

/// Where a bare URL starting at `start` ends, leaving sentence punctuation outside it.
fn url_end(text: &str, start: usize) -> usize {
    let tail = &text[start..];
    let mut url = &tail[..tail.find(|c: char| c.is_whitespace() || c == '<').unwrap_or(tail.len())];
    while let Some(last) = url.chars().next_back() {
        let unbalanced = last == ')' && url.matches(')').count() > url.matches('(').count();
        if unbalanced || "?!.,:;*_~'\"".contains(last) {
            url = &url[..url.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    start + url.len()
}

/// The email address around the `@` at `at`, if there is one.
fn email_around(b: &[u8], at: usize, floor: usize) -> Option<(usize, usize)> {
    let local = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'-' | b'_');
    let domain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_');
    let mut start = at;
    while start > floor && local(b[start - 1]) {
        start -= 1;
    }
    let mut end = at + 1;
    while end < b.len() && domain(b[end]) {
        end += 1;
    }
    while end > at + 1 && b[end - 1] == b'.' {
        end -= 1;
    }
    let valid = start < at && b[at + 1..end].contains(&b'.') && !matches!(b[end - 1], b'-' | b'_');
    valid.then_some((start, end))
}

/// The complete page. `base` is the Markdown file's folder, so relative images resolve.
pub fn page(body: &str, base: Option<&Path>) -> String {
    let body = match base {
        Some(base) => inline_local_images(body, base),
        None => body.to_owned(),
    };
    format!(
        "<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src * data: file:; media-src * file:; style-src 'unsafe-inline'; font-src data:\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n<style>{CSS}</style>\n</head>\n<body><article>{body}</article></body>\n</html>\n"
    )
}

/// Gives a [`page`] pure white or black paper, for web views that can't show what is
/// behind them. Left to itself, Chromium paints a dark page dark grey.
pub fn on_solid_paper(page: &str) -> String {
    let paper = "html { background: #fff; }\n\
                 @media (prefers-color-scheme: dark) { html { background: #000; } }\n</style>";
    page.replacen("</style>", paper, 1)
}

/// Points relative links at the files next to the document, for web views that can't be
/// given a base address. Links to places within the page are left alone.
pub fn link_local_files(html: &str, base: &Path, address: impl Fn(&Path) -> String) -> String {
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(found) = html[from..].find("<a href=\"") {
        let value = from + found + "<a href=\"".len();
        let Some(length) = html[value..].find('"') else { break };
        from = value + length;
        let link = html[value..from].replace("&amp;", "&");
        if link.starts_with('#') {
            continue;
        }
        if let Some(path) = local_path(&link, base) {
            out.push_str(&html[copied..value]);
            out.push_str(&address(&path).replace('&', "&amp;").replace('"', "%22"));
            copied = from;
        }
    }
    out.push_str(&html[copied..]);
    out
}

/// Web views won't read local files for a string of HTML, so images the document references
/// next to itself (`![](shot.png)`) are embedded as data URLs. Only image files are read.
fn inline_local_images(html: &str, base: &Path) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(found) = lower[from..].find("<img") {
        let tag = from + found;
        from = tag + 4;
        if lower.as_bytes().get(from).is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_') {
            continue;
        }
        let tag_end = lower[from..].find('>').map_or(lower.len(), |p| from + p);
        let attribute = lower[from..tag_end]
            .match_indices("src=\"")
            .map(|(p, _)| from + p)
            .find(|&p| matches!(lower.as_bytes()[p - 1], b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'' | b'/'));
        let Some(attribute) = attribute else { continue };
        let value = attribute + 5;
        let Some(length) = html[value..].find('"') else { continue };
        let source = html[value..value + length].replace("&amp;", "&");
        if let Some(data) = data_url(&source, base) {
            out.push_str(&html[copied..value]);
            out.push_str(&data);
            copied = value + length;
        }
        from = value + length;
    }
    out.push_str(&html[copied..]);
    out
}

fn data_url(source: &str, base: &Path) -> Option<String> {
    let path = local_path(source, base)?;
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        _ => return None,
    };
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() >= MAX_IMAGE_BYTES {
        return None;
    }
    Some(format!("data:{mime};base64,{}", base64(&std::fs::read(path).ok()?)))
}

/// The file a link or image source points at, or `None` when it is not a local file.
pub fn local_path(source: &str, base: &Path) -> Option<PathBuf> {
    let source = source.split(['?', '#']).next()?;
    if source.is_empty() || source.starts_with("//") {
        return None;
    }
    if let Some(rest) = source.strip_prefix("file://") {
        let rest = percent_decode(rest.strip_prefix("localhost").unwrap_or(rest));
        // "file:///C:/x" has a slash before the drive letter.
        let rest = match rest.as_bytes() {
            [b'/', d, b':', ..] if d.is_ascii_alphabetic() => rest[1..].to_owned(),
            _ => rest,
        };
        return Some(PathBuf::from(rest));
    }
    // A scheme ("data:", "https:") means it is not a file; one letter is a Windows drive.
    if let Some(colon) = source.find(':')
        && colon > 1
        && !source[..colon].contains(['/', '\\'])
    {
        return None;
    }
    Some(base.join(percent_decode(source)))
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c))) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

const CSS: &str = r#"
:root {
  --fg: #1f2328; --muted: #59636e; --bg: transparent; --border: #d1d9e0; --soft: #f6f8fa;
  --link: #0969da; --code-bg: #f6f8fa; --mark: #fff8c5;
  --k: #cf222e; --s: #0a3069; --c: #6e7781; --n: #0550ae; --f: #8250df; --t: #953800;
  --tag: #116329; --del: #82071e; --del-bg: #ffebe9; --add-bg: #dafbe1;
}
@media (prefers-color-scheme: dark) {
  :root {
    --fg: #e6edf3; --muted: #9198a1; --border: #3d444d; --soft: #151b23;
    --link: #4493f8; --code-bg: #151b23; --mark: #bb800926;
    --k: #ff7b72; --s: #a5d6ff; --c: #8b949e; --n: #79c0ff; --f: #d2a8ff; --t: #ffa657;
    --tag: #7ee787; --del: #ffa198; --del-bg: #490202; --add-bg: #04260f;
  }
}
html { background: var(--bg); }
body {
  margin: 0; color: var(--fg); background: var(--bg);
  font: 15px/1.6 -apple-system, BlinkMacSystemFont, "Segoe UI", "Helvetica Neue", sans-serif;
  -webkit-font-smoothing: antialiased; word-wrap: break-word;
}
article { max-width: 860px; margin: 0 auto; padding: 36px 44px 64px; }
article > :first-child { margin-top: 0 !important; }
h1, h2, h3, h4, h5, h6 { margin: 1.5em 0 0.6em; font-weight: 600; line-height: 1.25; }
h1 { font-size: 2em; padding-bottom: .3em; border-bottom: 1px solid var(--border); }
h2 { font-size: 1.5em; padding-bottom: .3em; border-bottom: 1px solid var(--border); }
h3 { font-size: 1.25em; } h4 { font-size: 1em; } h5 { font-size: .875em; }
h6 { font-size: .85em; color: var(--muted); }
p, ul, ol, blockquote, table, pre, dl { margin: 0 0 1em; }
a { color: var(--link); text-decoration: none; } a:hover { text-decoration: underline; }
ul, ol { padding-left: 2em; } li + li { margin-top: .25em; }
li > input[type=checkbox] { margin: 0 .4em .2em -1.4em; vertical-align: middle; }
li:has(> input[type=checkbox]) { list-style: none; }
blockquote { padding: 0 1em; color: var(--muted); border-left: .25em solid var(--border); }
hr { height: .25em; margin: 1.5em 0; background: var(--border); border: 0; }
img { max-width: 100%; }
table { border-collapse: collapse; display: block; width: max-content; max-width: 100%; overflow: auto; }
th, td { padding: 6px 13px; border: 1px solid var(--border); }
th { font-weight: 600; } tr:nth-child(2n) { background: var(--soft); }
code, pre { font: 12.5px/1.5 ui-monospace, "SF Mono", Menlo, "Cascadia Mono", Consolas, monospace; }
:not(pre) > code { padding: .2em .4em; background: var(--code-bg); border-radius: 6px; font-size: 85%; }
pre { position: relative; padding: 16px; overflow: auto; background: var(--code-bg); border-radius: 8px; }
pre > code { white-space: pre; tab-size: 4; }
pre > .lang {
  position: absolute; top: 6px; right: 10px; font: 11px -apple-system, "Segoe UI", sans-serif;
  color: var(--muted); text-transform: lowercase; user-select: none;
}
pre.front-matter { border-left: 3px solid var(--border); }
mark { background: var(--mark); color: inherit; }
del { color: var(--muted); }
kbd {
  padding: 2px 5px; font: 11px ui-monospace, Consolas, monospace; border: 1px solid var(--border);
  border-bottom-width: 2px; border-radius: 4px; background: var(--soft);
}
details { margin-bottom: 1em; } summary { cursor: pointer; }
.hljs-keyword, .hljs-operator { color: var(--k); }
.hljs-string, .hljs-link { color: var(--s); }
.hljs-comment { color: var(--c); font-style: italic; }
.hljs-number, .hljs-attr { color: var(--n); }
.hljs-title, .hljs-meta { color: var(--f); }
.hljs-type, .hljs-built_in, .hljs-variable { color: var(--t); }
.hljs-name, .hljs-regexp { color: var(--tag); }
.hljs-section { color: var(--n); font-weight: 600; }
.hljs-emphasis { font-style: italic; } .hljs-strong { font-weight: 600; }
.hljs-addition { color: var(--tag); background: var(--add-bg); }
.hljs-deletion { color: var(--del); background: var(--del-bg); }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_paper_follows_light_and_dark() {
        let page = on_solid_paper(&page("<p>text</p>", None));
        assert!(page.contains("(prefers-color-scheme: dark) { html { background: #000; } }\n</style>"), "{page}");
        assert_eq!(page.matches("</style>").count(), 1);
    }

    #[test]
    fn renders_github_flavored_markdown() {
        let html = render("# Hello, `World`!\n\n- [x] done\n- [ ] todo\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n~~no~~\n");
        assert!(html.contains("<h1 id=\"hello-world\">"), "{html}");
        assert!(html.contains("type=\"checkbox\""), "{html}");
        assert!(html.contains("<table>"), "{html}");
        assert!(html.contains("<del>no</del>"), "{html}");
    }

    #[test]
    fn highlights_code_blocks_and_escapes_unknown_ones() {
        let html = render("```JS title\nconst a = \"<b>\";\n```\n\n```nope\n<x>\n```\n");
        assert!(html.contains("<span class=\"lang\">js</span>"), "{html}");
        assert!(html.contains("<span class=\"hljs-keyword\">const</span>"), "{html}");
        assert!(html.contains("&lt;b&gt;"), "{html}");
        assert!(html.contains("<code class=\"hljs\">&lt;x&gt;"), "{html}");
    }

    #[test]
    fn separates_front_matter() {
        let html = render("---\ntitle: A\n---\nBody\n");
        assert!(html.starts_with("<pre class=\"front-matter\">"), "{html}");
        assert!(html.contains("<p>Body</p>"), "{html}");
        // A rule at the top without a closing line is just a rule.
        assert!(render("---\n\ntext\n").contains("<hr />"));
    }

    #[test]
    fn links_bare_addresses_once() {
        let html = render(
            "See https://a.example/x_y_(z). Or www.b.example, a@c.example!\n\n[t https://d.example](https://e.example) `https://f.example`\n",
        );
        assert!(html.contains("<a href=\"https://a.example/x_y_(z)\">https://a.example/x_y_(z)</a>."), "{html}");
        assert!(html.contains("<a href=\"http://www.b.example\">www.b.example</a>,"), "{html}");
        assert!(html.contains("<a href=\"mailto:a@c.example\">a@c.example</a>!"), "{html}");
        assert_eq!(html.matches("<a ").count(), 4, "{html}");
        assert_eq!(linkify("no links @ all http:// www. x@y"), None);
    }

    #[test]
    fn embeds_only_local_images() {
        let dir = crate::workspace::tests::temp_dir("md");
        std::fs::write(dir.join("a b.png"), b"hello").unwrap();
        std::fs::write(dir.join("secret.txt"), b"secret").unwrap();
        let body = render(
            "![x](<a b.png>) ![y](secret.txt) ![z](https://x.example/a.png) <img alt=\"q\" src=\"missing.png\">",
        );
        let page = page(&body, Some(&dir));
        assert!(page.contains("src=\"data:image/png;base64,aGVsbG8=\""), "{page}");
        assert!(page.contains("src=\"secret.txt\""));
        assert!(page.contains("src=\"https://x.example/a.png\""));
        assert!(page.contains("src=\"missing.png\""));
        assert!(page.contains("default-src 'none'"));
    }

    #[test]
    fn encodes_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn local_links_become_full_addresses() {
        let html = render("[a](other.md) [b](https://example.com) [c](#top) [d](mailto:x@example.com)");
        let linked = link_local_files(&html, Path::new("/notes"), |p| format!("file://{}", p.display()));
        // The separator between folder and file differs between platforms.
        let other = format!("href=\"file://{}\"", Path::new("/notes").join("other.md").display());
        assert!(linked.contains(&other), "{linked}");
        assert!(linked.contains("href=\"https://example.com\""));
        assert!(linked.contains("href=\"#top\""));
        assert!(linked.contains("href=\"mailto:x@example.com\""));
    }
}
