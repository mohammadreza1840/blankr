//! Reading and writing documents on Windows. Plain-text files stay plain text, keeping
//! their line endings; notes that carry formatting are written as RTF so bold, size,
//! underline and alignment survive.

use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use blankr_core::rtf;
use blankr_core::text::{Decoded, decode};
use blankr_core::theme::{NOTE_FONT_SIZE, Rgba, TEXT, rgb};
use blankr_core::workspace::Platform;
use blankr_ui::win::windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use blankr_ui::win::windows::Win32::System::SystemInformation::GetLocalTime;
use blankr_ui::win::{NOTE_FACE, desktop_directory, richedit::RichEdit};

/// A tab's text with its formatting.
#[derive(Debug, Clone, Default)]
pub struct Content {
    /// Line breaks are `\n`.
    pub text: Rc<str>,
    /// Rich text whose default-colored words are "automatic", so it suits either theme.
    /// Only kept when there is something plain text can't hold.
    pub rtf: Option<Rc<[u8]>>,
    pub formatted: bool,
    /// The file uses Windows line endings.
    pub crlf: bool,
}

/// Text colors that mean "whatever the theme says".
fn default_colors() -> [Rgba; 3] {
    [TEXT.light, TEXT.dark, rgb(0x000000)]
}

impl Content {
    fn plain(text: &str) -> Content {
        Content { crlf: text.contains("\r\n"), text: text.replace("\r\n", "\n").into(), ..Content::default() }
    }

    /// The content of a rich text control.
    pub fn from_control(edit: &RichEdit, crlf: bool) -> Content {
        let text = edit.visible_text().into();
        let rtf = edit.rtf().map(|data| rtf::to_automatic_color(&data, &default_colors()));
        let formatted = rtf.as_deref().is_some_and(|data| rtf::has_formatting(data, NOTE_FONT_SIZE));
        let keep = formatted || rtf.as_deref().is_some_and(rtf::has_custom_color);
        Content { text, rtf: rtf.filter(|_| keep).map(Rc::from), formatted, crlf }
    }

    fn with_line_endings(&self) -> String {
        if self.crlf { self.text.replace('\n', "\r\n") } else { self.text.to_string() }
    }
}

/// Text in the computer's own legacy encoding.
fn decode_legacy(data: &[u8]) -> Option<String> {
    // SAFETY: the first call sizes the buffer the second one fills.
    unsafe {
        let length = MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), data, None);
        let mut units = vec![0u16; usize::try_from(length).ok().filter(|&l| l > 0)?];
        let written = MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), data, Some(&mut units));
        units.truncate(usize::try_from(written).ok()?);
        Some(String::from_utf16_lossy(&units))
    }
}

fn is_rich_text(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtf"))
}

/// Writes beside the file and moves into place, so a crash never leaves half a file.
fn write_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_string_lossy();
    let partial = path.with_file_name(format!("~{name}.{}.blankr", std::process::id()));
    std::fs::write(&partial, data)?;
    std::fs::rename(&partial, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

pub struct WinPlatform {
    /// A hidden text control that converts between rich and plain text.
    pub scratch: RichEdit,
}

impl WinPlatform {
    /// Plain text as a rich document in the note style.
    fn rich(&self, text: &str) -> Option<Vec<u8>> {
        self.scratch.set_text(text);
        self.scratch.set_base_style(NOTE_FACE, NOTE_FONT_SIZE, TEXT.light);
        self.scratch.rtf().map(|data| rtf::to_automatic_color(&data, &default_colors()))
    }

    fn read_rtf(&self, data: &[u8]) -> Option<Content> {
        if !data.starts_with(b"{\\rtf") || !self.scratch.set_rtf(data) {
            return None;
        }
        let data = rtf::to_automatic_color(data, &default_colors());
        let content = Content {
            text: self.scratch.visible_text().into(),
            formatted: rtf::has_formatting(&data, NOTE_FONT_SIZE),
            rtf: Some(data.into()),
            crlf: true,
        };
        self.scratch.set_text("");
        Some(content)
    }
}

impl Platform for WinPlatform {
    type Content = Content;

    fn empty(&self) -> Content {
        Content { crlf: true, ..Content::default() }
    }

    fn code_content(&self, text: &str) -> Content {
        Content::plain(text)
    }

    fn plain_text(&self, content: &Content) -> String {
        content.with_line_endings()
    }

    fn is_empty(&self, content: &Content) -> bool {
        content.text.is_empty() && !self.has_attachments(content)
    }

    fn has_formatting(&self, content: &Content) -> bool {
        content.formatted
    }

    fn has_attachments(&self, content: &Content) -> bool {
        content.rtf.as_deref().is_some_and(rtf::has_attachments)
    }

    fn read_document(&self, path: &Path) -> io::Result<Content> {
        let unreadable = || io::Error::new(io::ErrorKind::InvalidData, "not readable text");
        let data = std::fs::read(path)?;
        if is_rich_text(path) {
            return self.read_rtf(&data).ok_or_else(unreadable);
        }
        match decode(&data) {
            Decoded::Text(text) => Ok(Content::plain(&text)),
            Decoded::Binary => Err(unreadable()),
            Decoded::UnknownEncoding => decode_legacy(&data).map(|t| Content::plain(&t)).ok_or_else(unreadable),
        }
    }

    fn write_document(&self, content: &Content, path: &Path) -> io::Result<()> {
        if !is_rich_text(path) {
            return write_atomically(path, content.with_line_endings().as_bytes());
        }
        match &content.rtf {
            Some(data) => write_atomically(path, data),
            None => {
                let data = self.rich(&content.text).ok_or_else(|| io::Error::other("could not create RTF"))?;
                write_atomically(path, &data)
            }
        }
    }

    // "BLKW1 <f|p> <crlf|lf>\n", then rich or plain text.
    fn encode_snapshot(&self, content: &Content) -> Option<Vec<u8>> {
        let (kind, body) = match &content.rtf {
            Some(data) => ('f', &data[..]),
            None => ('p', content.text.as_bytes()),
        };
        let endings = if content.crlf { "crlf" } else { "lf" };
        let mut out = format!("BLKW1 {kind} {endings}\n").into_bytes();
        out.extend_from_slice(body);
        Some(out)
    }

    fn decode_snapshot(&self, data: &[u8]) -> Option<Content> {
        let newline = data.iter().position(|&b| b == b'\n')?;
        let (header, body) = (std::str::from_utf8(&data[..newline]).ok()?, &data[newline + 1..]);
        let mut parts = header.split(' ');
        if parts.next()? != "BLKW1" {
            return None;
        }
        let (kind, crlf) = (parts.next()?, parts.next()? == "crlf");
        let content = match kind {
            "f" => self.read_rtf(body)?,
            _ => Content { text: std::str::from_utf8(body).ok()?.into(), ..Content::default() },
        };
        Some(Content { crlf, ..content })
    }

    fn desktop_directory(&self) -> Option<PathBuf> {
        desktop_directory().filter(|p| p.is_dir())
    }

    fn timestamp_name(&self) -> String {
        // SAFETY: a query returning a plain structure.
        let t = unsafe { GetLocalTime() };
        format!("{:04}-{:02}-{:02}_{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blankr_ui::win::instance;
    use blankr_ui::win::windows::Win32::Foundation::HWND;
    use blankr_ui::win::windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
    };
    use blankr_ui::win::windows::core::w;

    /// A production RichEdit inside an invisible parent, owned by this test thread.
    struct TestEdit {
        parent: HWND,
        edit: RichEdit,
    }

    impl TestEdit {
        fn new() -> Self {
            // SAFETY: the test owns the COM apartment and its windows on this thread.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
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
                    Some(instance()),
                    None,
                )
                .unwrap()
            };
            let edit = RichEdit::new(parent);
            edit.detach();
            Self { parent, edit }
        }
    }

    impl Drop for TestEdit {
        fn drop(&mut self) {
            // SAFETY: destroying the parent also destroys its child RichEdit.
            unsafe {
                DestroyWindow(self.parent).unwrap();
                CoUninitialize();
            }
        }
    }

    #[test]
    fn native_spacing_only_content_roundtrips_and_single_spacing_becomes_plain() {
        let source = TestEdit::new();
        let text = "First paragraph\nSecond paragraph";
        source.edit.set_text(text);
        source.edit.set_base_style(NOTE_FACE, NOTE_FONT_SIZE, TEXT.light);
        let plain = Content::from_control(&source.edit, true);
        assert!(!plain.formatted);
        assert!(plain.rtf.is_none());

        source.edit.select_all();
        source.edit.grow_line_spacing(5);
        let spaced = Content::from_control(&source.edit, true);
        assert_eq!(&*spaced.text, text);
        assert!(spaced.formatted);
        assert!(spaced.crlf);
        let rtf = spaced.rtf.as_deref().expect("line spacing alone must retain RTF");

        let restored = TestEdit::new();
        assert!(restored.edit.set_rtf(rtf));
        assert_eq!(restored.edit.text(), text);
        for at in [0, restored.edit.len()] {
            restored.edit.set_selection(at, 0);
            assert_eq!(restored.edit.format().line_spacing, 1.5);
        }
        let roundtrip = Content::from_control(&restored.edit, true);
        assert!(roundtrip.formatted);
        assert!(roundtrip.rtf.is_some());

        restored.edit.select_all();
        restored.edit.grow_line_spacing(-5);
        let single = Content::from_control(&restored.edit, true);
        assert_eq!(&*single.text, text);
        assert!(!single.formatted);
        assert!(single.rtf.is_none(), "single spacing alone must not retain RTF");
    }

    /// An actual image decoder input, so the persistence test starts with insertion.
    fn red_pixel_bitmap() -> Vec<u8> {
        let mut bytes = vec![0u8; 58];
        bytes[..2].copy_from_slice(b"BM");
        bytes[2..6].copy_from_slice(&58u32.to_le_bytes());
        bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
        bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&1i32.to_le_bytes());
        bytes[22..26].copy_from_slice(&1i32.to_le_bytes());
        bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
        bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
        bytes[54..58].copy_from_slice(&[0, 0, 255, 0]);
        bytes
    }

    #[test]
    fn attachments_survive_snapshot_disk_and_user_text_promotion() {
        use blankr_core::attachments::AttachmentStore;
        use blankr_core::workspace::Workspace;

        let root = std::env::temp_dir().join(format!("blankr-persistence-{}", blankr_core::session::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let image = root.join("red.bmp");
        std::fs::write(&image, red_pixel_bitmap()).unwrap();
        let file = root.join("report فارسی #1.pdf");
        std::fs::write(&file, b"attachment bytes").unwrap();
        let attachment = AttachmentStore::new(root.join("attachments")).import(&file).unwrap();
        std::fs::remove_file(&file).unwrap();

        let source = TestEdit::new();
        source.edit.set_markdown_paste(true);
        source.edit.set_base_style(NOTE_FACE, NOTE_FONT_SIZE, TEXT.light);
        let scratch = TestEdit::new();
        let platform = WinPlatform { scratch: scratch.edit };
        source.edit.insert_image_file(&image).unwrap();
        let image_only = Content::from_control(&source.edit, true);
        assert!(image_only.text.trim().is_empty(), "there is no ordinary image text");
        assert!(platform.has_attachments(&image_only));
        assert!(!platform.is_empty(&Content { text: "".into(), ..image_only.clone() }));
        assert!(rtf::has_embedded_objects(image_only.rtf.as_deref().unwrap()));

        source.edit.set_text("");
        super::super::attachments::insert_file(source.edit, &attachment);
        let file_only = Content::from_control(&source.edit, true);
        assert!(platform.has_attachments(&file_only));
        assert!(file_only.text.contains(&attachment.name));
        assert!(!file_only.text.contains("HYPERLINK"), "plain exports keep only the visible label");
        assert!(!rtf::has_embedded_objects(file_only.rtf.as_deref().unwrap()));

        for (index, content) in [image_only, file_only].into_iter().enumerate() {
            let snapshot = platform.encode_snapshot(&content).unwrap();
            let restored = platform.decode_snapshot(&snapshot).unwrap();
            assert!(platform.has_attachments(&restored));
            assert_eq!(restored.rtf, content.rtf);
            assert_eq!(restored.crlf, content.crlf);

            let rich_path = root.join(format!("roundtrip-{index}.rtf"));
            platform.write_document(&restored, &rich_path).unwrap();
            let reloaded = platform.read_document(&rich_path).unwrap();
            assert_eq!(reloaded.rtf, content.rtf);
            assert!(platform.has_attachments(&reloaded));

            let original = root.join(format!("original-{index}.txt"));
            std::fs::write(&original, "keep original").unwrap();
            let mut workspace =
                Workspace::open(WinPlatform { scratch: scratch.edit }, root.join(format!("session-{index}")));
            assert!(workspace.open_files(std::slice::from_ref(&original)).is_empty());
            let id = workspace.selected_id().to_owned();
            workspace.set_active_content(&id, content.clone());
            workspace.mark_edited();
            workspace.save_all_for_termination().unwrap();
            assert_eq!(std::fs::read_to_string(&original).unwrap(), "keep original");
            let promoted = workspace.active().file.as_ref().unwrap();
            assert_eq!(promoted.extension().unwrap(), "rtf");
            let saved = workspace.platform.read_document(promoted).unwrap();
            assert_eq!(saved.rtf, content.rtf);
        }
        assert_eq!(std::fs::read(&attachment.path).unwrap(), b"attachment bytes");
        std::fs::remove_dir_all(root).unwrap();
    }
}
