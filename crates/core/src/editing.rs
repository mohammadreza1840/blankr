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
    line.trim_start_matches([' ', '\t']).starts_with([UNCHECKED, CHECKED])
}

/// Obsidian task prefixes become the note editor's clickable checkboxes.
pub fn checklist_from_markdown(text: &str) -> String {
    map_checklist_lines(text, |line, out| {
        let (checkbox, rest) = if let Some(rest) = line.strip_prefix("- [ ]") {
            (UNCHECKED, rest)
        } else if let Some(rest) = line.strip_prefix("- [x]").or_else(|| line.strip_prefix("- [X]")) {
            (CHECKED, rest)
        } else {
            return false;
        };
        if !task_boundary(rest) {
            return false;
        }
        out.push(checkbox);
        out.push_str(rest);
        true
    })
}

/// Plain-text copies of note checkboxes use Markdown task prefixes.
pub fn checklist_to_markdown(text: &str) -> String {
    map_checklist_lines(text, |line, out| {
        let mut chars = line.chars();
        let prefix = match chars.next() {
            Some(UNCHECKED) => "- [ ]",
            Some(CHECKED) => "- [x]",
            _ => return false,
        };
        if !task_boundary(chars.as_str()) {
            return false;
        }
        out.push_str(prefix);
        out.push_str(chars.as_str());
        true
    })
}

fn task_boundary(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with([' ', '\t', '\r', '\n', '\u{2028}', '\u{2029}'])
}

fn map_checklist_lines(text: &str, mut convert: impl FnMut(&str, &mut String) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive(['\r', '\n', '\u{2028}', '\u{2029}']) {
        let bare = line.trim_start_matches([' ', '\t']);
        out.push_str(&line[..line.len() - bare.len()]);
        if !convert(bare, &mut out) {
            out.push_str(bare);
        }
    }
    out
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
    let checklist = bare.trim_start_matches([' ', '\t']);
    let indent = &bare[..bare.len() - checklist.len()];
    let mut chars = checklist.chars();
    let first = chars.next()?;
    if first != UNCHECKED && first != CHECKED {
        return None;
    }
    match chars.as_str() {
        // An empty item: remove the whole line and stop continuing.
        "" | " " => Some(Edit::new(line_start, crate::text::utf16_len(line), "")),
        rest if rest.starts_with(' ') => Some(Edit::new(sel_start, sel_len, format!("\n{indent}{UNCHECKED} "))),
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
    fn imports_and_exports_obsidian_tasks() {
        let markdown = "- [ ] پنل رصد\n- [x] افزودن لیست منابع جدید و واکشی آن ها";
        let native = "☐ پنل رصد\n☑ افزودن لیست منابع جدید و واکشی آن ها";
        assert_eq!(checklist_from_markdown(markdown), native);
        assert_eq!(checklist_to_markdown(native), markdown);
        assert_eq!(checklist_from_markdown("- [X] Done 😀"), "☑ Done 😀");
    }

    #[test]
    fn task_conversion_preserves_indentation_and_line_breaks() {
        let markdown = "Title\r\n\t- [ ] one\r  - [x] two\n\n- [ ]\u{2028}- [x]\u{2029}End\n";
        let native = "Title\r\n\t☐ one\r  ☑ two\n\n☐\u{2028}☑\u{2029}End\n";
        assert_eq!(checklist_from_markdown(markdown), native);
        assert_eq!(checklist_to_markdown(native), markdown);
        assert!(is_checklist_line("\t☐ one"));
        assert_eq!(note_newline("  ☑ done", 0, 8, 0).unwrap().insert, "\n  ☐ ");
    }

    #[test]
    fn task_conversion_leaves_other_text_alone() {
        for text in
            ["", "plain 😀", "inline - [ ] task", "- [y] task", "- [] task", "- [x]word", "☐tight", "inline ☑ done"]
        {
            assert_eq!(checklist_from_markdown(text), text);
            assert_eq!(checklist_to_markdown(text), text);
        }
        assert_eq!(checklist_from_markdown("- [ ]\titem\n- [x] done\n☐ already"), "☐\titem\n☑ done\n☐ already");
        assert_eq!(checklist_to_markdown("☐ one\n☑ two\n- [ ] already"), "- [ ] one\n- [x] two\n- [ ] already");
    }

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
