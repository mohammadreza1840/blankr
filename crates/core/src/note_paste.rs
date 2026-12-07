//! Markdown headings pasted into a rich note, with offsets native text controls use.
//! Body text and blank lines stay as written; code blocks are never rewritten.

use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::editing::checklist_from_markdown;
use crate::text::utf16_len;

/// Plain note text plus the ranges that need heading typography.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotePaste {
    /// Newlines are LF, as in the rest of the editor.
    pub text: String,
    pub headings: Vec<Heading>,
}

/// A heading's content, excluding its final newline, in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heading {
    pub start: usize,
    pub len: usize,
    pub level: u8,
}

impl Heading {
    /// Font size relative to the note's body font.
    pub fn font_scale(self) -> f64 {
        match self.level {
            1 => 2.0,
            2 => 1.65,
            3 => 1.4,
            4 => 1.2,
            5 => 1.1,
            _ => 1.0,
        }
    }

    /// Space before the heading, in multiples of the body font's point size.
    pub fn space_before(self) -> f64 {
        match self.level {
            1 | 2 => 1.2,
            3 | 4 => 1.0,
            _ => 0.8,
        }
    }

    /// Space after the heading, in multiples of the body font's point size.
    pub fn space_after(self) -> f64 {
        match self.level {
            1 | 2 => 0.5,
            _ => 0.4,
        }
    }
}

struct Block {
    range: Range<usize>,
    /// `None` protects a literal code block; `Some` replaces a heading's Markdown.
    heading: Option<(u8, String)>,
}

/// Recognizes CommonMark ATX and setext headings without treating code or hashtags as headings.
/// Only heading syntax and checklist prefixes are converted; other body text stays literal.
pub fn parse(source: &str) -> NotePaste {
    let source = source.replace("\r\n", "\n").replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    let mut blocks = Vec::new();
    let mut heading: Option<(Range<usize>, u8, String)> = None;
    for (event, range) in Parser::new(&source).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => heading = Some((range, level as u8, String::new())),
            Event::End(TagEnd::Heading(_)) => {
                if let Some((range, level, text)) = heading.take() {
                    blocks.push(Block { range, heading: Some((level, text)) });
                }
            }
            Event::Start(Tag::CodeBlock(_)) => blocks.push(Block { range, heading: None }),
            Event::Text(text) | Event::Code(text) | Event::InlineHtml(text) => {
                if let Some((_, _, content)) = &mut heading {
                    content.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, _, content)) = &mut heading {
                    content.push('\n');
                }
            }
            _ => {}
        }
    }

    let mut result = NotePaste { text: String::with_capacity(source.len()), headings: Vec::new() };
    let mut at = 0;
    let mut offset = 0;
    for block in blocks {
        let before = checklist_from_markdown(&source[at..block.range.start]);
        offset += utf16_len(&before);
        result.text.push_str(&before);
        if let Some((level, text)) = block.heading {
            let len = utf16_len(&text);
            result.headings.push(Heading { start: offset, len, level });
            result.text.push_str(&text);
            offset += len;
            if source[block.range.clone()].ends_with('\n') {
                result.text.push('\n');
                offset += 1;
            }
        } else {
            let literal = &source[block.range.clone()];
            result.text.push_str(literal);
            offset += utf16_len(literal);
        }
        at = block.range.end;
    }
    result.text.push_str(&checklist_from_markdown(&source[at..]));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heading_text(paste: &NotePaste, heading: &Heading) -> String {
        String::from_utf16(&paste.text.encode_utf16().skip(heading.start).take(heading.len).collect::<Vec<_>>())
            .unwrap()
    }

    #[test]
    fn converts_every_heading_level_with_distinct_typography() {
        let paste = parse("# one\n## two ##\n### three\n#### four\n##### five\n###### six\n");
        assert_eq!(paste.text, "one\ntwo\nthree\nfour\nfive\nsix\n");
        assert_eq!(paste.headings.iter().map(|h| h.level).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
        assert_eq!(
            paste.headings.iter().map(|h| heading_text(&paste, h)).collect::<Vec<_>>(),
            ["one", "two", "three", "four", "five", "six"]
        );
        let sizes: Vec<_> = paste.headings.iter().map(|h| h.font_scale()).collect();
        assert!(sizes.windows(2).all(|pair| pair[0] > pair[1]));
        assert!(paste.headings.iter().all(|h| h.space_before() > h.space_after() && h.space_after() > 0.0));
    }

    #[test]
    fn preserves_paragraphs_and_tracks_persian_emoji_and_checklist_offsets() {
        let paste = parse("مقدمه 😀\r\n\r\n- [ ] کار\r\n\r\n## عنوان فارسی 😀\r\n\r\nمتن پایانی\r\n");
        assert_eq!(paste.text, "مقدمه 😀\n\n☐ کار\n\nعنوان فارسی 😀\n\nمتن پایانی\n");
        assert_eq!(paste.headings, [Heading { start: utf16_len("مقدمه 😀\n\n☐ کار\n\n"), len: 14, level: 2 }]);
        assert_eq!(heading_text(&paste, &paste.headings[0]), "عنوان فارسی 😀");
    }

    #[test]
    fn displays_inline_heading_content_and_setext_headings() {
        let paste = parse(
            "# **عنوان** با `code` و [پیوند](https://example.com) &amp; 😀\n\nعنوان دوم\n===\n\nThird\nline\n---\n",
        );
        assert_eq!(paste.text, "عنوان با code و پیوند & 😀\n\nعنوان دوم\n\nThird\nline\n");
        assert_eq!(paste.headings.iter().map(|h| h.level).collect::<Vec<_>>(), [1, 1, 2]);
        assert_eq!(heading_text(&paste, &paste.headings[2]), "Third\nline");
    }

    #[test]
    fn leaves_code_blocks_hashtags_and_escaped_markers_literal() {
        let source = "#hashtag\n\\# escaped\n####### seven\n\n```md\n# code\n- [ ] literal\n```\n\n    # indented code\n    - [x] literal\n\n## Heading\n\n- [x] Done\n";
        let paste = parse(source);
        assert_eq!(paste.text, source.replace("## Heading", "Heading").replace("- [x] Done", "☑ Done"));
        assert_eq!(paste.headings.len(), 1);
        assert_eq!(heading_text(&paste, &paste.headings[0]), "Heading");
    }

    #[test]
    fn handles_empty_headings_indentation_and_all_newline_styles() {
        let paste = parse("  ## عنوان ##\r#\u{2028}# ###\u{2029}\nplain");
        assert_eq!(paste.text, "  عنوان\n\n\n\nplain");
        assert_eq!(paste.headings[0], Heading { start: 2, len: 5, level: 2 });
        assert_eq!(paste.headings[1].len, 0);
        assert_eq!(paste.headings[2].len, 0);
        assert_eq!(parse("").text, "");
    }
}
