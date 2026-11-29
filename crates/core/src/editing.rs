//! Checklists, numbered lists and auto-indent, expressed as small edits that either
//! native text control can apply. All offsets are UTF-16 code units.

pub const UNCHECKED: char = '\u{2610}'; // ☐
pub const CHECKED: char = '\u{2611}'; // ☑

/// Replace `len` units at `start` with `insert`, then put the caret at `caret`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub len: usize,
    pub insert: String,
    pub caret: usize,
}

impl Edit {
    fn new(start: usize, len: usize, insert: impl Into<String>) -> Self {
        let insert = insert.into();
        let caret = start + crate::text::utf16_len(&insert);
        Edit { start, len, insert, caret }
    }
}

/// "12. " at the start of a line, after optional indentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberedPrefix {
    pub indent: String,
    pub number: u32,
    /// UTF-16 length of indent + "12. ".
    pub len: usize,
}

pub fn numbered_prefix(line: &str) -> Option<NumberedPrefix> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) {
        return None;
    }
    let after = &rest.as_bytes()[digits..];
    if after.first() != Some(&b'.') || !matches!(after.get(1), Some(b' ' | b'\t')) {
        return None;
    }
    Some(NumberedPrefix {
        indent: indent.to_owned(),
        number: rest[..digits].parse().ok()?,
        len: indent_len + digits + 2,
    })
}

pub fn is_checklist_line(line: &str) -> bool {
    line.starts_with([UNCHECKED, CHECKED])
}

fn trim_newlines(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n', '\u{2028}', '\u{2029}'])
}

/// A new line in code starts at the same indentation as the current one.
/// `before_caret` is the current line up to the selection start.
pub fn code_newline(before_caret: &str, sel_start: usize, sel_len: usize) -> Edit {
    let indent: String = before_caret.chars().take_while(|&c| c == ' ' || c == '\t').collect();
    Edit::new(sel_start, sel_len, format!("\n{indent}"))
}

/// Return in a note: continue a numbered list or checklist, or end it on an empty item.
/// `line` is the whole current line including its newline; `None` means "type a normal newline".
pub fn note_newline(line: &str, line_start: usize, sel_start: usize, sel_len: usize) -> Option<Edit> {
    let bare = trim_newlines(line);
    if let Some(p) = numbered_prefix(bare) {
        let indent_len = crate::text::utf16_len(&p.indent);
        if bare[p.len..].trim().is_empty() {
            return Some(Edit::new(line_start + indent_len, p.len - indent_len, ""));
        }
        return Some(Edit::new(sel_start, sel_len, format!("\n{}{}. ", p.indent, p.number + 1)));
    }
    let mut chars = bare.chars();
    let first = chars.next()?;
    if first != UNCHECKED && first != CHECKED {
        return None;
    }
    match chars.as_str() {
        // An empty item: remove the whole line and stop continuing.
        "" | " " => Some(Edit::new(line_start, crate::text::utf16_len(line), "")),
        rest if rest.starts_with(' ') => Some(Edit::new(sel_start, sel_len, format!("\n{UNCHECKED} "))),
        _ => None,
    }
}

/// The checklist button: a fresh box, on its own line.
pub fn insert_checklist(previous_char: Option<char>, sel_start: usize, sel_len: usize) -> Edit {
    let lead = match previous_char {
        None | Some('\n') | Some('\r') => "",
        _ => "\n",
    };
    Edit::new(sel_start, sel_len, format!("{lead}{UNCHECKED} "))
}

/// The numbered-list button: number the current line (continuing from the line above),
/// or remove the number if it already has one.
pub fn toggle_numbered(line: &str, line_start: usize, previous_line: Option<&str>, caret: usize) -> Edit {
    if let Some(p) = numbered_prefix(line) {
        let indent_len = crate::text::utf16_len(&p.indent);
        let start = line_start + indent_len;
        let len = p.len - indent_len;
        let caret = if caret >= start + len { caret - len } else { start };
        return Edit { start, len, insert: String::new(), caret };
    }
    let number = previous_line.and_then(numbered_prefix).map_or(1, |p| p.number + 1);
    let indent_len = line.chars().take_while(|&c| c == ' ' || c == '\t').count();
    let at = line_start + indent_len;
    let insert = format!("{number}. ");
    let shift = insert.len();
    Edit { start: at, len: 0, insert, caret: caret.max(at) + shift }
}

/// The other state of a checkbox, if `c` is one.
pub fn toggled_box(c: char) -> Option<char> {
    match c {
        UNCHECKED => Some(CHECKED),
        CHECKED => Some(UNCHECKED),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbered_prefixes() {
        assert_eq!(numbered_prefix("  12. x"), Some(NumberedPrefix { indent: "  ".into(), number: 12, len: 6 }));
        assert_eq!(numbered_prefix("1.x"), None);
        assert_eq!(numbered_prefix("1234. x"), None);
        assert_eq!(numbered_prefix("a. x"), None);
    }

    #[test]
    fn continues_and_ends_numbered_lists() {
        let e = note_newline("  3. milk\n", 10, 19, 0).unwrap();
        assert_eq!((e.start, e.insert.as_str()), (19, "\n  4. "));
        assert_eq!(e.caret, 25);
        let end = note_newline("  4. \n", 10, 15, 0).unwrap();
        assert_eq!((end.start, end.len, end.insert.as_str()), (12, 3, ""));
    }

    #[test]
    fn continues_and_ends_checklists() {
        let e = note_newline("\u{2611} done", 0, 6, 0).unwrap();
        assert_eq!(e.insert, "\n\u{2610} ");
        let end = note_newline("\u{2610} \n", 7, 9, 0).unwrap();
        assert_eq!((end.start, end.len, end.insert.as_str()), (7, 3, ""));
        assert!(note_newline("plain", 0, 5, 0).is_none());
        assert!(note_newline("", 0, 0, 0).is_none());
        assert!(note_newline("\u{2610}tight", 0, 6, 0).is_none());
    }

    #[test]
    fn keeps_code_indentation() {
        assert_eq!(code_newline("\t  let x", 8, 0).insert, "\n\t  ");
    }

    #[test]
    fn checklist_starts_its_own_line() {
        assert_eq!(insert_checklist(None, 0, 0).insert, "\u{2610} ");
        assert_eq!(insert_checklist(Some('a'), 1, 0).insert, "\n\u{2610} ");
        assert_eq!(insert_checklist(Some('\n'), 1, 0).caret, 3);
    }

    #[test]
    fn toggles_numbering() {
        let on = toggle_numbered("eggs", 8, Some("1. milk\n"), 12);
        assert_eq!((on.start, on.insert.as_str(), on.caret), (8, "2. ", 15));
        let off = toggle_numbered("2. eggs", 8, None, 15);
        assert_eq!((off.start, off.len, off.caret), (8, 3, 12));
        let inside = toggle_numbered("2. eggs", 8, None, 9);
        assert_eq!(inside.caret, 8);
    }
}
