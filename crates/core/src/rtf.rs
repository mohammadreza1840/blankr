//! The few things Blankr needs to know about rich text on Windows: whether a note uses
//! anything a plain text file can't hold, and how to keep the theme's text color out of
//! saved files.

use crate::theme::Rgba;

#[derive(Debug, Clone, PartialEq)]
enum Token<'a> {
    Open,
    Close,
    /// A control word and its number.
    Word(&'a str, Option<i32>),
    /// An escaped or ordinary character that is part of the text.
    Text,
    /// `{\*` marks a group that readers may skip.
    Ignorable,
}

struct Tokens<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Iterator for Tokens<'a> {
    /// The token and the bytes it covers.
    type Item = (Token<'a>, std::ops::Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let start = self.at;
            let &byte = self.data.get(start)?;
            self.at += 1;
            let token = match byte {
                b'{' => Token::Open,
                b'}' => Token::Close,
                b'\r' | b'\n' | 0 => continue,
                b'\\' => {
                    let &next = self.data.get(self.at)?;
                    if next.is_ascii_alphabetic() {
                        let word = self.take(u8::is_ascii_alphabetic);
                        let negative = self.data.get(self.at) == Some(&b'-')
                            && self.data.get(self.at + 1).is_some_and(u8::is_ascii_digit);
                        self.at += usize::from(negative);
                        let digits = self.take(u8::is_ascii_digit);
                        let number = std::str::from_utf8(digits).ok().and_then(|d| d.parse::<i32>().ok());
                        let number = number.map(|n| if negative { -n } else { n });
                        // One space after a control word belongs to it.
                        self.at += usize::from(self.data.get(self.at) == Some(&b' '));
                        let word = std::str::from_utf8(word).unwrap_or_default();
                        if word == "bin" {
                            self.at = (self.at + number.unwrap_or(0).max(0) as usize).min(self.data.len());
                        }
                        Token::Word(word, number)
                    } else {
                        self.at += 1;
                        match next {
                            b'*' => Token::Ignorable,
                            b'\'' => {
                                self.at = (self.at + 2).min(self.data.len());
                                Token::Text
                            }
                            // A backslash before a line break means a new paragraph.
                            b'\r' | b'\n' => Token::Word("par", None),
                            _ => Token::Text,
                        }
                    }
                }
                _ => Token::Text,
            };
            return Some((token, start..self.at));
        }
    }
}

impl<'a> Tokens<'a> {
    fn new(data: &'a [u8]) -> Self {
        Tokens { data, at: 0 }
    }

    fn take(&mut self, wanted: impl Fn(&u8) -> bool) -> &'a [u8] {
        let data: &'a [u8] = self.data;
        let start = self.at;
        while data.get(self.at).is_some_and(&wanted) {
            self.at += 1;
        }
        &data[start..self.at]
    }
}

/// Groups that describe the document instead of being part of its text.
fn is_destination(word: &str) -> bool {
    matches!(
        word,
        "fonttbl" | "colortbl" | "stylesheet" | "info" | "listtable" | "listoverridetable" | "header" | "footer"
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ContentDestination {
    #[default]
    Body,
    Field,
    Instruction,
    Blocked,
}

#[derive(Clone, Default)]
struct ContentGroup {
    destination: ContentDestination,
    prefix: bool,
    ignorable: bool,
    instruction: String,
}

/// Finds attachment destinations and hyperlink instructions only in document content.
/// An unknown ignorable destination must not make its nested controls look visible.
fn has_rich_content(rtf: &[u8], hyperlinks: bool) -> bool {
    let mut group = ContentGroup::default();
    let mut stack = Vec::new();
    for (token, range) in Tokens::new(rtf) {
        match token {
            Token::Open => {
                let destination = group.destination;
                stack.push(group);
                group = ContentGroup { destination, prefix: true, ..ContentGroup::default() };
            }
            Token::Close => group = stack.pop().unwrap_or_default(),
            Token::Ignorable if group.prefix => group.ignorable = true,
            Token::Word(word, _) if group.prefix => {
                group.prefix = false;
                if group.destination == ContentDestination::Blocked {
                    continue;
                }
                match word {
                    "pict" | "object" if group.destination != ContentDestination::Instruction => return true,
                    "field" => group.destination = ContentDestination::Field,
                    "fldinst" if group.destination == ContentDestination::Field => {
                        group.destination = ContentDestination::Instruction;
                    }
                    // Word uses these ignorable wrappers around its image representation.
                    "shppict" | "nonshppict" => group.destination = ContentDestination::Body,
                    _ if group.ignorable || is_destination(word) => {
                        group.destination = ContentDestination::Blocked;
                    }
                    _ => {}
                }
            }
            Token::Text if group.destination == ContentDestination::Instruction && hyperlinks => {
                // The instruction's first plain word identifies the field. URLs and
                // labels containing "HYPERLINK" do not turn other fields into links.
                let bytes = &rtf[range];
                if bytes.len() != 1 || !bytes[0].is_ascii() {
                    group.destination = ContentDestination::Blocked;
                } else if bytes[0].is_ascii_whitespace() {
                    if group.instruction.eq_ignore_ascii_case("HYPERLINK") {
                        return true;
                    }
                    if !group.instruction.is_empty() {
                        group.destination = ContentDestination::Blocked;
                    }
                } else if group.instruction.len() < "HYPERLINK".len() {
                    group.instruction.push(char::from(bytes[0]));
                } else {
                    group.destination = ContentDestination::Blocked;
                }
            }
            Token::Text => group.prefix = false,
            _ => {}
        }
    }
    false
}

/// Whether a note contains a picture or embedded object, even without ordinary text.
pub fn has_embedded_objects(rtf: &[u8]) -> bool {
    has_rich_content(rtf, false)
}

/// Whether plain text would lose a picture, embedded object, or hyperlink target.
/// Windows file attachments use named hyperlink fields whose target must be retained.
pub fn has_attachments(rtf: &[u8]) -> bool {
    has_rich_content(rtf, true)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Alignment {
    Left,
    Right,
    Other,
}

#[derive(Clone, Copy)]
struct State {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    half_points: i32,
    alignment: Alignment,
    right_to_left: bool,
    line_spacing: i32,
    multiple_spacing: bool,
    hidden: bool,
}

/// Whether any of the text is bold, italic, underlined, struck through, resized, moved
/// from its natural edge, has custom line spacing, or there is an attachment or link.
pub fn has_formatting(rtf: &[u8], note_points: f64) -> bool {
    if has_attachments(rtf) {
        return true;
    }
    let normal = (note_points * 2.0).round() as i32;
    let mut state = State {
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        half_points: normal,
        alignment: Alignment::Left,
        right_to_left: false,
        line_spacing: 0,
        multiple_spacing: false,
        hidden: false,
    };
    let mut stack = Vec::new();
    let formatted = |s: &State| {
        let natural = if s.right_to_left { Alignment::Right } else { Alignment::Left };
        !s.hidden
            && (s.bold
                || s.italic
                || s.underline
                || s.strike
                || s.alignment != natural
                || s.half_points != normal
                || (s.line_spacing != 0 && (!s.multiple_spacing || s.line_spacing != 240)))
    };
    for (token, _) in Tokens::new(rtf) {
        match token {
            Token::Open => stack.push(state),
            Token::Close => {
                // The document's own closing brace keeps nothing to restore.
                if let Some(previous) = stack.pop() {
                    state = previous;
                }
            }
            Token::Ignorable => state.hidden = true,
            Token::Text => {
                if formatted(&state) {
                    return true;
                }
            }
            Token::Word(word, number) => {
                let on = number != Some(0);
                match word {
                    "b" => state.bold = on,
                    "i" => state.italic = on,
                    "ulnone" => state.underline = false,
                    "ulc" => {}
                    w if w.starts_with("ul") => state.underline = on,
                    "strike" | "striked" => state.strike = on,
                    "fs" => state.half_points = number.unwrap_or(24),
                    "qc" | "qj" => state.alignment = Alignment::Other,
                    "qr" => state.alignment = Alignment::Right,
                    "ql" => state.alignment = Alignment::Left,
                    "rtlpar" => state.right_to_left = true,
                    "ltrpar" => state.right_to_left = false,
                    "sl" => state.line_spacing = number.unwrap_or(0),
                    "slmult" => state.multiple_spacing = on,
                    "pard" => {
                        state.alignment = Alignment::Left;
                        state.right_to_left = false;
                        state.line_spacing = 0;
                        state.multiple_spacing = false;
                    }
                    "plain" => {
                        state = State {
                            bold: false,
                            italic: false,
                            underline: false,
                            strike: false,
                            half_points: 24,
                            ..state
                        };
                    }
                    "par" | "line" | "tab" | "u" if formatted(&state) => return true,
                    w if is_destination(w) => state.hidden = true,
                    _ => {}
                }
            }
        }
    }
    false
}

struct ColorTable {
    /// From the opening brace to just past the closing one.
    span: std::ops::Range<usize>,
    /// Entry 0 is usually the empty "automatic" color.
    colors: Vec<Option<(i32, i32, i32)>>,
}

fn color_table(rtf: &[u8]) -> Option<ColorTable> {
    let mut tokens = Tokens::new(rtf);
    let mut opened = 0;
    while let Some((token, range)) = tokens.next() {
        match token {
            Token::Open => opened = range.start,
            Token::Word("colortbl", _) => {
                let mut colors = Vec::new();
                let (mut color, mut set) = ((0, 0, 0), false);
                for (token, range) in tokens.by_ref() {
                    match token {
                        Token::Word("red", n) => (color.0, set) = (n.unwrap_or(0), true),
                        Token::Word("green", n) => (color.1, set) = (n.unwrap_or(0), true),
                        Token::Word("blue", n) => (color.2, set) = (n.unwrap_or(0), true),
                        Token::Text if rtf[range.start] == b';' => {
                            colors.push(set.then_some(color));
                            (color, set) = ((0, 0, 0), false);
                        }
                        Token::Close => return Some(ColorTable { span: opened..range.end, colors }),
                        _ => {}
                    }
                }
                return None;
            }
            _ => {}
        }
    }
    None
}

/// Rewrites every `\cfN` for which `change` names another entry.
fn replace_colors(rtf: &[u8], from: usize, change: impl Fn(i32) -> Option<usize>) -> Vec<u8> {
    let mut out = rtf[..from].to_vec();
    let mut copied = from;
    for (token, range) in (Tokens { data: rtf, at: from }) {
        if let Token::Word("cf", Some(index)) = token
            && let Some(new) = change(index)
        {
            out.extend_from_slice(&rtf[copied..range.start]);
            out.extend_from_slice(format!("\\cf{new}").as_bytes());
            // Keep the delimiting space the original had.
            if rtf[range.end - 1] == b' ' {
                out.push(b' ');
            }
            copied = range.end;
        } else if token == Token::Word("plain", None)
            && let Some(new) = change(0)
        {
            out.extend_from_slice(&rtf[copied..range.start]);
            out.extend_from_slice(format!("\\plain\\cf{new} ").as_bytes());
            copied = range.end;
        }
    }
    out.extend_from_slice(&rtf[copied..]);
    out
}

/// RichEdit writes its conventional hyperlink blue into copied fields even when
/// the link was inserted with the note's theme color. Reset only those link
/// result runs; identical colors in ordinary text stay intentional colors.
fn automatic_link_colors(rtf: &[u8]) -> Vec<u8> {
    let Some(table) = color_table(rtf) else { return rtf.to_vec() };
    let conventional = |index: i32| {
        matches!(
            usize::try_from(index).ok().and_then(|i| table.colors.get(i).copied().flatten()),
            Some((0, 0, 255) | (128, 0, 128))
        )
    };
    #[derive(Clone, Default)]
    struct Group {
        field: Option<usize>,
        instruction: bool,
        result: bool,
        prefix: bool,
        ignorable: bool,
        blocked: bool,
    }
    #[derive(Default)]
    struct Field {
        instruction: String,
        finished: bool,
        hyperlink: bool,
    }
    let mut fields = Vec::<Field>::new();
    let mut group = Group::default();
    let mut stack = Vec::new();
    let mut out = Vec::with_capacity(rtf.len());
    let mut copied = 0;
    for (token, range) in Tokens::new(rtf) {
        match token {
            Token::Open => {
                stack.push(group.clone());
                group.prefix = true;
                group.ignorable = false;
            }
            Token::Close => group = stack.pop().unwrap_or_default(),
            Token::Ignorable if group.prefix => group.ignorable = true,
            Token::Word(word, number) => {
                if group.prefix {
                    group.prefix = false;
                    if group.blocked {
                        continue;
                    }
                    match word {
                        "field" => {
                            group.field = Some(fields.len());
                            fields.push(Field::default());
                            group.instruction = false;
                            group.result = false;
                        }
                        "fldinst" if group.field.is_some() => group.instruction = true,
                        "fldrslt" if group.field.is_some() => group.result = true,
                        _ if group.ignorable || is_destination(word) || matches!(word, "pict" | "object") => {
                            group.blocked = true;
                        }
                        _ => {}
                    }
                }
                if !group.blocked
                    && group.result
                    && group.field.is_some_and(|i| fields[i].hyperlink)
                    && word == "cf"
                    && number.is_some_and(conventional)
                {
                    out.extend_from_slice(&rtf[copied..range.start]);
                    out.extend_from_slice(b"\\cf0");
                    if rtf[range.end - 1] == b' ' {
                        out.push(b' ');
                    }
                    copied = range.end;
                }
            }
            Token::Text => {
                group.prefix = false;
                if !group.blocked
                    && group.instruction
                    && let Some(field) = group.field.map(|i| &mut fields[i])
                    && !field.finished
                {
                    let bytes = &rtf[range];
                    if bytes.len() != 1 || !bytes[0].is_ascii() {
                        field.finished = true;
                    } else if bytes[0].is_ascii_whitespace() {
                        if !field.instruction.is_empty() {
                            field.hyperlink = field.instruction.eq_ignore_ascii_case("HYPERLINK");
                            field.finished = true;
                        }
                    } else if field.instruction.len() < "HYPERLINK".len() {
                        field.instruction.push(char::from(bytes[0]));
                    } else {
                        field.finished = true;
                    }
                }
            }
            _ => {}
        }
    }
    out.extend_from_slice(&rtf[copied..]);
    out
}

/// Turns text in any of the `defaults` back into "automatic", so a saved note doesn't
/// carry the theme it was written in.
pub fn to_automatic_color(rtf: &[u8], defaults: &[Rgba]) -> Vec<u8> {
    let normalized = automatic_link_colors(rtf);
    let rtf = normalized.as_slice();
    let Some(table) = color_table(rtf) else { return rtf.to_vec() };
    let is_default = |index: i32| {
        let color = usize::try_from(index).ok().and_then(|i| table.colors.get(i).copied().flatten());
        color.is_some_and(|(r, g, b)| {
            defaults.iter().any(|d| (i32::from(d.r), i32::from(d.g), i32::from(d.b)) == (r, g, b))
        })
    };
    replace_colors(rtf, table.span.end, |index| (index != 0 && is_default(index)).then_some(0))
}

/// Whether any text has a color of its own.
pub fn has_custom_color(rtf: &[u8]) -> bool {
    Tokens::new(rtf).any(|(token, _)| matches!(token, Token::Word("cf", Some(n)) if n != 0))
}

/// Shows "automatic" text in `color`.
pub fn with_default_color(rtf: &[u8], color: Rgba) -> Vec<u8> {
    let normalized = automatic_link_colors(rtf);
    let rtf = normalized.as_slice();
    let entry = format!("\\red{}\\green{}\\blue{};", color.r, color.g, color.b);
    let (mut document, index) = match color_table(rtf) {
        Some(table) => {
            let mut document = rtf.to_vec();
            let close = table.span.end - 1;
            document.splice(close..close, entry.into_bytes());
            (document, table.colors.len())
        }
        None => {
            // After the font table if there is one, else after the header.
            let at = header_end(rtf);
            let mut document = rtf.to_vec();
            document.splice(at..at, format!("{{\\colortbl ;{entry}}}").into_bytes());
            (document, 1)
        }
    };
    let Some(table) = color_table(&document) else { return document };
    let mut body = replace_colors(&document, table.span.end, |i| (i == 0).then_some(index));
    // Applies from the start of the text.
    body.splice(table.span.end..table.span.end, format!("\\cf{index} ").into_bytes());
    document = body;
    document
}

fn header_end(rtf: &[u8]) -> usize {
    let mut depth = 0;
    let mut in_fonts = 0;
    let mut header = 0;
    for (token, range) in Tokens::new(rtf) {
        match token {
            Token::Open => depth += 1,
            Token::Close => {
                if depth == in_fonts {
                    return range.end;
                }
                depth -= 1;
            }
            Token::Word("fonttbl", _) => in_fonts = depth,
            Token::Word("rtf", _) => header = range.end,
            _ => {}
        }
    }
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::rgb;

    /// What the Windows text control writes.
    fn doc(body: &str) -> Vec<u8> {
        format!(
            "{{\\rtf1\\ansi\\ansicpg1252\\deff0\\nouicompat{{\\fonttbl{{\\f0\\fnil\\fcharset0 Segoe UI;}}}}\r\n\
             {{\\*\\generator Riched20 10.0}}\\viewkind4\\uc1 \r\n\\pard\\f0\\fs22 {body}\\par\r\n}}\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn natural_rtl_alignment_keeps_notes_plain() {
        assert!(!has_formatting(&doc("\\rtlpar\\qr \\u1587?\\u1604?\\u1575?\\u1605?"), 11.0));
        assert!(!has_formatting(&doc("\\qr\\rtlpar \\u1587?\\par\\pard English"), 11.0));
        assert!(has_formatting(&doc("\\rtlpar\\qc \\u1587?"), 11.0));
        assert!(has_formatting(&doc("\\rtlpar\\qr\\b \\u1587?"), 11.0));
        assert!(has_formatting(&doc("\\rtlpar\\qr \\u1587?\\par\\pard\\qr English"), 11.0));
    }

    #[test]
    fn plain_notes_have_no_formatting() {
        assert!(!has_formatting(&doc("hello \\{braces\\} and caf\\'e9 \\u9744?"), 11.0));
        assert!(!has_formatting(&doc(""), 11.0));
        // A style switched on and off again around no text.
        assert!(!has_formatting(&doc("a\\b\\b0 b\\ulnone c\\ql d"), 11.0));
    }

    #[test]
    fn finds_each_kind_of_formatting() {
        for body in [
            "\\b bold\\b0 ",
            "\\i it\\i0 ",
            "\\ul under\\ulnone ",
            "\\strike gone\\strike0 ",
            "\\fs28 big\\fs22 ",
            "\\qc middle",
            "{\\b grouped}",
            "{\\pict\\pngblip 8950}",
            "\\b\\u9731?\\b0 ",
        ] {
            assert!(has_formatting(&doc(body), 11.0), "{body}");
        }
    }

    #[test]
    fn line_spacing_keeps_notes_formatted_until_reset() {
        for body in [
            "\\sl264\\slmult1 spaced",
            "\\sl360\\slmult1 spaced",
            "\\sl480\\slmult1 spaced",
            "\\sl240\\slmult0 exact",
            "\\sl-240\\slmult0 exact",
            "\\sl360\\slmult1\\rtlpar\\qr \\u1587?",
            "\\sl360\\slmult1\\par",
        ] {
            assert!(has_formatting(&doc(body), 11.0), "{body}");
        }
        for body in [
            "\\sl240\\slmult1 single",
            "\\sl0\\slmult0 single",
            "\\sl0\\slmult1 single",
            "\\sl360\\slmult1\\sl240 single",
            "\\sl360\\slmult1\\pard single",
            "{\\sl360\\slmult1 }single",
            "{\\*\\unknown \\sl360\\slmult1 hidden}single",
        ] {
            assert!(!has_formatting(&doc(body), 11.0), "{body}");
        }
    }

    #[test]
    fn formatting_ends_with_its_group() {
        assert!(!has_formatting(&doc("{\\b }plain"), 11.0));
        assert!(!has_formatting(&doc("{\\*\\unknown \\b hidden}plain"), 11.0));
    }

    #[test]
    fn embedded_attachments_are_kept_without_text() {
        for body in [
            "{\\pict\\pngblip 89504E47}",
            "{\\*\\pict\\dibitmap0 28000000}",
            "{\\*\\shppict{\\pict\\pngblip 89504E47}}",
            "{\\nonshppict{\\pict\\wmetafile8 0100}}",
            "{\\object\\objemb{\\*\\objclass Package}{\\*\\objdata 0100}}",
            "{\\*\\object\\objemb{\\*\\objdata 0100}}",
        ] {
            let rich = doc(body);
            assert!(has_embedded_objects(&rich), "{body}");
            assert!(has_attachments(&rich), "{body}");
            assert!(has_formatting(&rich, 11.0), "{body}");
        }
        for body in [
            r"\\pict and \\object are literal text",
            r"{\*\unknown {\pict\pngblip 8950}}",
            r"{\info{\pict\pngblip 8950}}",
            r"{\fonttbl{\object fake}}",
            r"{\*\objdata \pict 8950}",
            r"{\*\unknown\bin5 \pict}",
        ] {
            let rich = doc(body);
            assert!(!has_embedded_objects(&rich), "{body}");
            assert!(!has_attachments(&rich), "{body}");
            assert!(!has_formatting(&rich, 11.0), "{body}");
        }
    }

    #[test]
    fn hyperlink_fields_keep_their_targets_without_extra_styling() {
        for body in [
            r#"{\field{\*\fldinst HYPERLINK "file:///C:/files/report.pdf"}{\fldrslt report.pdf}}"#,
            r#"{\field{\*\fldinst  hyperlink "file:///C:/files/report.pdf"}{\fldrslt report.pdf}}"#,
        ] {
            let rich = doc(body);
            assert!(has_attachments(&rich), "{body}");
            assert!(has_formatting(&rich, 11.0), "{body}");
            assert!(!has_embedded_objects(&rich), "a file link is not an embedded object");
        }
        for body in [
            r#"{\field{\*\fldinst DATE}{\fldrslt HYPERLINK}}"#,
            r#"{\field{\*\fldinst HYPERLINKED "file:///C:/files/report.pdf"}{\fldrslt report.pdf}}"#,
            r#"{\*\fldinst HYPERLINK "file:///C:/files/report.pdf"}"#,
            r#"{\*\unknown{\field{\*\fldinst HYPERLINK "file:///report.pdf"}{\fldrslt report.pdf}}}"#,
            r"\\field \\fldinst HYPERLINK",
        ] {
            assert!(!has_attachments(&doc(body)), "{body}");
            assert!(!has_formatting(&doc(body), 11.0), "{body}");
        }
    }

    const WHITE: Rgba = rgb(0xE5E5E7);
    const BLACK: Rgba = rgb(0x1D1D1F);

    fn colored(body: &str) -> Vec<u8> {
        format!(
            "{{\\rtf1\\ansi{{\\fonttbl{{\\f0 Segoe UI;}}}}{{\\colortbl ;\\red229\\green229\\blue231;\\red255\\green0\\blue0;}}\
             \\pard\\f0\\fs22 {body}\\par}}"
        )
        .into_bytes()
    }

    #[test]
    fn theme_colors_are_not_saved_but_others_are() {
        let saved = to_automatic_color(&colored("\\cf1 a\\cf2 red\\cf0 b\\cf1\\b c"), &[WHITE, BLACK]);
        let text = String::from_utf8(saved.clone()).unwrap();
        assert!(text.contains("\\cf0 a\\cf2 red\\cf0 b\\cf0\\b c"), "{text}");
        assert!(has_custom_color(&saved));
        assert!(!has_custom_color(&to_automatic_color(&colored("\\cf1 a"), &[WHITE])));
    }

    #[test]
    fn conventional_link_colors_follow_the_theme_without_recoloring_body_text() {
        let rtf = br#"{\rtf1\ansi{\colortbl ;\red0\green0\blue255;\red128\green0\blue128;\red255\green0\blue0;}\cf1 Blue body\cf2 Purple body{{\field{\*\fldinst{HYPERLINK "file:///C:/file.pdf"}}{\fldrslt{\cf1 Blue link}{\cf2 Visited link}{\cf3 Custom red}}}}\cf1 Blue body again}"#;
        let saved = String::from_utf8(to_automatic_color(rtf, &[WHITE, BLACK])).unwrap();
        assert!(saved.contains("\\cf1 Blue body\\cf2 Purple body"), "{saved}");
        assert!(saved.contains("{\\cf0 Blue link}{\\cf0 Visited link}{\\cf3 Custom red}"), "{saved}");
        assert!(saved.contains("\\cf1 Blue body again"));
        assert!(saved.contains("file:///C:/file.pdf"));
        let shown = String::from_utf8(with_default_color(rtf, WHITE)).unwrap();
        assert!(shown.contains("{\\cf4 Blue link}{\\cf4 Visited link}{\\cf3 Custom red}"), "{shown}");
        assert!(shown.contains("\\cf1 Blue body\\cf2 Purple body"));

        for body in [
            r#"{\field{\*\fldinst MERGEFIELD HYPERLINK}{\fldrslt\cf1 Blue field}}"#,
            r#"{\info{\field{\*\fldinst HYPERLINK "file:///C:/file.pdf"}{\fldrslt\cf1 Metadata}}}"#,
            r#"{\*\unknown{\field{\*\fldinst HYPERLINK "file:///C:/file.pdf"}{\fldrslt\cf1 Ignored}}}"#,
        ] {
            let rich = format!("{{\\rtf1{{\\colortbl ;\\red0\\green0\\blue255;}}{body}}}");
            assert_eq!(automatic_link_colors(rich.as_bytes()), rich.as_bytes());
        }
    }

    #[test]
    fn automatic_text_takes_the_theme_color() {
        let shown = String::from_utf8(with_default_color(&colored("a\\cf2 red\\cf0 b"), BLACK)).unwrap();
        assert!(shown.contains("\\red29\\green29\\blue31;}\\cf3 "), "{shown}");
        assert!(shown.contains("a\\cf2 red\\cf3 b"), "{shown}");
    }

    #[test]
    fn adds_a_color_table_when_there_is_none() {
        let shown = String::from_utf8(with_default_color(&doc("hi"), WHITE)).unwrap();
        assert!(shown.contains("{\\colortbl ;\\red229\\green229\\blue231;}\\cf1 "), "{shown}");
        assert!(shown.find("fonttbl").unwrap() < shown.find("colortbl").unwrap());
        // And it comes straight back out.
        let saved = to_automatic_color(shown.as_bytes(), &[WHITE]);
        assert!(!has_custom_color(&saved));
        assert!(!has_formatting(&saved, 11.0));
    }

    #[test]
    fn survives_broken_input() {
        for broken in [&b"{\\rtf1"[..], b"\\", b"{\\colortbl ;\\red1", b"}}}}", b"\\bin99999", b""] {
            has_formatting(broken, 11.0);
            with_default_color(broken, WHITE);
            to_automatic_color(broken, &[WHITE]);
        }
    }
}
