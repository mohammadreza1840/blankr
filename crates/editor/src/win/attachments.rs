//! File attachments are managed copies, displayed as named links in a rich note.

use std::path::{Path, PathBuf};

use blankr_core::attachments::Attachment;
use blankr_core::markdown;
use blankr_ui::win::richedit::RichEdit;
use blankr_ui::win::windows::Win32::Foundation::{HWND, POINT};
use blankr_ui::win::windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use blankr_ui::win::windows::Win32::UI::Controls::RichEdit::*;
use blankr_ui::win::windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use blankr_ui::win::windows::core::Interface;
use blankr_ui::win::{from_wide, send_ref};

/// File copies from Explorer use a shell file list rather than Unicode text.
pub fn clipboard_files(owner: HWND) -> Vec<PathBuf> {
    const CF_HDROP: u32 = 15;
    // SAFETY: clipboard handles are borrowed only until CloseClipboard.
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return Vec::new();
        }
        let paths = GetClipboardData(CF_HDROP).map_or_else(
            |_| Vec::new(),
            |handle| {
                let drop = HDROP(handle.0);
                (0..DragQueryFileW(drop, u32::MAX, None))
                    .filter_map(|index| {
                        let mut name = vec![0; DragQueryFileW(drop, index, None) as usize + 1];
                        DragQueryFileW(drop, index, Some(&mut name));
                        let path = PathBuf::from(from_wide(&name));
                        path.is_file().then_some(path)
                    })
                    .collect()
            },
        );
        let _ = CloseClipboard();
        paths
    }
}

pub fn insert_file(edit: RichEdit, attachment: &Attachment) {
    let (start, _) = edit.selection();
    let before = start > 0 && edit.text_range(start - 1, 1) != "\n";
    let mut fragment = String::from("{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Segoe UI;}}\\uc1 ");
    if before {
        fragment.push_str("\\par ");
    }
    fragment.push_str("\\pard\\plain\\f0\\fs22\\ltrpar\\ql ");
    fragment.push_str("{\\field{\\*\\fldinst HYPERLINK \"");
    // file_url percent-encodes characters that could terminate this instruction.
    fragment.push_str(&attachment.file_url());
    fragment.push_str("\"}{\\fldrslt\\ul ");
    rtf_text(&mut fragment, &format!("📎 {}", attachment.name));
    fragment.push_str("}}\\par\\pard\\plain\\f0\\fs22 ");
    fragment.push('}');
    edit.insert_note_rtf(fragment.as_bytes());
    edit.scroll_to_caret();
}

fn rtf_text(out: &mut String, text: &str) {
    use std::fmt::Write;
    for unit in text.encode_utf16() {
        match unit {
            92 | 123 | 125 => {
                out.push('\\');
                out.push(char::from_u32(u32::from(unit)).unwrap());
            }
            32..=126 => out.push(char::from_u32(u32::from(unit)).unwrap()),
            _ => {
                let _ = write!(out, "\\u{}?", unit as i16);
            }
        }
    }
}

/// Friendly links are fields. TOM exposes their target without changing the selection.
pub fn target_at(edit: RichEdit, start: usize, end: usize) -> Option<PathBuf> {
    // TOM reports a friendly field's URL only for a nonempty character range.
    let length = edit.len();
    if length == 0 {
        return None;
    }
    let start = start.min(length - 1);
    let end = end.max(start.saturating_add(1)).min(length);
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    send_ref(edit.hwnd, EM_GETOLEINTERFACE, 0, &mut raw);
    if raw.is_null() {
        return None;
    }
    // SAFETY: RichEdit returns an owned OLE reference; ranges are within the document.
    let target = unsafe {
        let ole = IRichEditOle::from_raw(raw);
        let document = ole.cast::<ITextDocument>().ok()?;
        let range = document.Range(start as i32, end as i32).ok()?;
        let range = range.cast::<ITextRange2>().ok()?;
        range.GetURL().ok()?.to_string()
    };
    let target = target.trim_matches('"');
    if !target.starts_with("file://") {
        return None;
    }
    markdown::local_path(target, Path::new("")).map(|path| PathBuf::from(path.to_string_lossy().replace('/', "\\")))
}

pub fn target_near(edit: RichEdit, point: POINT) -> Option<PathBuf> {
    let at = edit.character_near(point);
    target_at(edit, at, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blankr_ui::win::windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
    use blankr_ui::win::windows::core::w;

    #[test]
    fn named_attachment_link_opens_its_managed_copy_after_rtf_roundtrip() {
        // SAFETY: this test owns its hidden control and COM apartment.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        }
        let parent = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                240,
                120,
                None,
                None,
                Some(blankr_ui::win::instance()),
                None,
            )
            .unwrap()
        };
        let edit = RichEdit::new(parent);
        edit.set_markdown_paste(true);
        let attachment = Attachment {
            path: PathBuf::from("C:\\Users\\PC\\Attachments\\report فارسی #1.pdf"),
            name: "report فارسی #1.pdf".to_owned(),
            size: 42,
        };
        edit.set_text("");
        insert_file(edit, &attachment);
        assert!(edit.text().contains(&attachment.name), "{}", edit.text());
        assert_eq!(target_at(edit, 3, 3), Some(attachment.path.clone()));
        let rtf = edit.rtf().unwrap();
        assert!(blankr_core::rtf::has_formatting(&rtf, 11.0));
        edit.undo();
        assert!(edit.text().is_empty());
        edit.redo();
        assert_eq!(target_at(edit, 3, 3), Some(attachment.path.clone()));
        assert!(edit.set_rtf(&rtf));
        assert_eq!(target_at(edit, 3, 3), Some(attachment.path));
        unsafe {
            DestroyWindow(parent).unwrap();
            CoUninitialize();
        }
    }
}
