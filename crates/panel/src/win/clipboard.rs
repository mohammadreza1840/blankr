//! Reading and writing the Windows clipboard. Windows says when it changes; contents are
//! only read once the privacy rules allow it.

use std::time::Duration;

use blankr_store::privacy::{self, Skip};
use blankr_store::{Clip, Kind, Settings, clipboard::MAX_ITEM_BYTES};
use blankr_ui::win::windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
use blankr_ui::win::windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use blankr_ui::win::windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use blankr_ui::win::windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use blankr_ui::win::windows::core::{BOOL, HSTRING};
use blankr_ui::win::{Encoding, app_id, convert_image, from_wide};

use super::system;

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

/// Type names stored with each history entry.
const TEXT: &str = "CF_UNICODETEXT";
const FILES: &str = "CF_HDROP";
const PNG: &str = "PNG";
/// Richer versions of text, kept so that formatting survives.
const RICH: &[&str] = &["Rich Text Format", "HTML Format"];
/// Programs set these to keep a copy out of clipboard histories.
const IGNORE: &str = "Clipboard Viewer Ignore";
const ALLOW_HISTORY: &str = "CanIncludeInClipboardHistory";
/// The size of an image preview, in pixels.
const THUMBNAIL: (u32, u32) = (176, 88);

fn registered(name: &str) -> u32 {
    // SAFETY: registering returns the same number each time.
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

/// Marks what this program itself puts on the clipboard, so it is not recorded again.
fn own_marker() -> String {
    format!("{}.from-history", app_id())
}

/// The clipboard, held open until dropped.
struct Open;

impl Open {
    /// Another program may be holding it for a moment.
    fn new(owner: HWND) -> Option<Open> {
        for attempt in 0..8 {
            // SAFETY: paired with CloseClipboard when the value is dropped.
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(5 << attempt.min(4)));
        }
        None
    }

    /// Every format on the clipboard, with the name of those that have one.
    fn formats(&self) -> Vec<(u32, String)> {
        let mut found = Vec::new();
        let mut format = 0;
        loop {
            // SAFETY: walking the open clipboard's formats.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return found;
            }
            let name = match format {
                CF_DIB => "CF_DIB".to_owned(),
                CF_UNICODETEXT => TEXT.to_owned(),
                CF_HDROP => FILES.to_owned(),
                _ => {
                    let mut buffer = [0u16; 256];
                    // SAFETY: a buffer of the length passed.
                    let length = unsafe { GetClipboardFormatNameW(format, &mut buffer) }.max(0) as usize;
                    from_wide(&buffer[..length])
                }
            };
            found.push((format, name));
        }
    }

    fn data(&self, format: u32, limit: usize) -> Option<Vec<u8>> {
        // SAFETY: the memory belongs to the clipboard and is only read while locked.
        unsafe {
            let handle = GetClipboardData(format).ok()?;
            let memory = HGLOBAL(handle.0);
            let size = GlobalSize(memory);
            if size == 0 || size > limit {
                return None;
            }
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec();
            let _ = GlobalUnlock(memory);
            Some(data)
        }
    }

    fn text(&self) -> Option<String> {
        let bytes = self.data(CF_UNICODETEXT, MAX_ITEM_BYTES * 2)?;
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Some(from_wide(&units))
    }

    fn files(&self) -> Option<Vec<String>> {
        // SAFETY: the drop list belongs to the clipboard and is only read here.
        unsafe {
            let drop = HDROP(GetClipboardData(CF_HDROP).ok()?.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            let paths: Vec<String> = (0..count)
                .map(|index| {
                    let mut buffer = vec![0u16; DragQueryFileW(drop, index, None) as usize + 1];
                    DragQueryFileW(drop, index, Some(&mut buffer));
                    from_wide(&buffer)
                })
                .filter(|p| !p.is_empty())
                .collect();
            (!paths.is_empty()).then_some(paths)
        }
    }

    fn set(&self, format: u32, data: &[u8]) -> bool {
        // SAFETY: the memory is filled while locked and owned by the clipboard once set.
        unsafe {
            let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)) else { return false };
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                let _ = GlobalFree(Some(memory));
                return false;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), pointer.cast::<u8>(), data.len());
            let _ = GlobalUnlock(memory);
            let set = SetClipboardData(format, Some(HANDLE(memory.0))).is_ok();
            if !set {
                let _ = GlobalFree(Some(memory));
            }
            set
        }
    }

    fn set_text(&self, text: &str) -> bool {
        let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        self.set(CF_UNICODETEXT, &bytes)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this value opened it.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// A device-independent bitmap as the BMP file it is missing a header for.
fn bmp_file(dib: &[u8]) -> Option<Vec<u8>> {
    let long = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = long(0)? as usize;
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let compression = long(16)?;
    let used = long(32)? as usize;
    let palette = if used != 0 {
        used
    } else if bits <= 8 {
        1 << bits
    } else {
        0
    };
    // BI_BITFIELDS with the smallest header keeps its color masks after it.
    let masks = if header == 40 && compression == 3 { 12 } else { 0 };
    let pixels = 14usize.checked_add(header)?.checked_add(masks)?.checked_add(palette.checked_mul(4)?)?;
    if pixels > dib.len() + 14 {
        return None;
    }
    let mut file = Vec::with_capacity(dib.len() + 14);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&u32::try_from(dib.len() + 14).ok()?.to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&u32::try_from(pixels).ok()?.to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

/// What was read from the clipboard, and the program it came from.
pub struct Copy {
    pub clip: Clip,
    /// The full path of that program, for its icon.
    pub program: Option<String>,
}

#[derive(Default)]
pub struct Monitor {
    /// The clipboard's change number last dealt with.
    seen: std::cell::Cell<u32>,
}

impl Monitor {
    fn number() -> u32 {
        // SAFETY: a query.
        unsafe { GetClipboardSequenceNumber() }
    }

    /// Whether there is something new, which is then considered seen.
    pub fn changed(&self) -> bool {
        let number = Self::number();
        self.seen.replace(number) != number
    }

    pub fn skip_current(&self) {
        self.seen.set(Self::number());
    }

    /// The new contents, if they may be kept.
    pub fn read(&self, owner: HWND, settings: &Settings) -> Option<Copy> {
        // SAFETY: queries about which windows hold the clipboard and the keyboard.
        let (source, front) = unsafe { (GetClipboardOwner().ok(), GetForegroundWindow()) };
        let source = source.and_then(system::program_of);
        let front = system::program_of(front);
        let program = source.clone().or_else(|| front.clone());
        let app_id = program.as_deref().map(|p| system::file_name(p).to_lowercase());

        let open = Open::new(owner)?;
        let formats = open.formats();
        let names: Vec<&str> = formats.iter().map(|(_, n)| n.as_str()).collect();
        let marker = own_marker();
        if names.contains(&marker.as_str()) || names.contains(&IGNORE) {
            return None;
        }
        let format = |name: &str| formats.iter().find(|(_, n)| n == name).map(|(f, _)| *f);
        if let Some(allow) = format(ALLOW_HISTORY)
            && open.data(allow, 64).is_some_and(|d| d.iter().take(4).all(|&b| b == 0))
        {
            return None;
        }
        // An excluded program is excluded whether it made the copy or is simply in front.
        for path in [source.as_deref(), front.as_deref()] {
            let id = path.map(|p| system::file_name(p).to_lowercase());
            if let Some(Skip::Disabled | Skip::MarkedPrivate | Skip::ExcludedApp) =
                privacy::check_source(&names, id.as_deref(), settings)
            {
                return None;
            }
        }
        let app_name = program.as_deref().and_then(system::description);
        let copy = |kind, contents, text, thumb| {
            let clip = Clip { kind, contents, text, app_id: app_id.clone(), app_name: app_name.clone(), thumb };
            Some(Copy { clip, program: program.clone() })
        };

        if format(FILES).is_some() {
            let paths = open.files()?.join("\n");
            return copy(Kind::Files, vec![(FILES.to_owned(), paths.clone().into_bytes())], paths, None);
        }
        // Spreadsheets and web pages offer pictures of text too; the text is more useful.
        if format(TEXT).is_some()
            && let Some(text) = open.text().filter(|t| !t.is_empty())
        {
            let mut contents = vec![(TEXT.to_owned(), text.clone().into_bytes())];
            let mut size = text.len();
            for name in RICH {
                if let Some(data) = format(name).and_then(|f| open.data(f, MAX_ITEM_BYTES))
                    && size + data.len() <= MAX_ITEM_BYTES
                {
                    size += data.len();
                    contents.push(((*name).to_owned(), data));
                }
            }
            return copy(Kind::Text, contents, text, None);
        }
        // Uncompressed pictures can be many times larger than the PNG made from them.
        let png = format(PNG).and_then(|f| open.data(f, MAX_ITEM_BYTES));
        let dib = if png.is_none() { format("CF_DIB").and_then(|f| open.data(f, MAX_ITEM_BYTES * 5)) } else { None };
        // Converting takes a moment, which other programs shouldn't have to wait for.
        drop(open);
        let (png, size) = match (png, dib) {
            (Some(png), _) => {
                let (_, size) = convert_image(&png, Encoding::Png, Some((1, 1)))?;
                (png, size)
            }
            (None, Some(dib)) => convert_image(&bmp_file(&dib)?, Encoding::Png, None)?,
            (None, None) => return None,
        };
        let thumb = convert_image(&png, Encoding::Png, Some(THUMBNAIL)).map(|t| t.0);
        let text = format!("Image {}\u{d7}{}", size.0, size.1);
        copy(Kind::Image, vec![(PNG.to_owned(), png)], text, thumb)
    }

    /// Puts a history entry back. `plain` keeps only the text.
    pub fn write(&self, owner: HWND, contents: &[(String, Vec<u8>)], plain: bool) -> bool {
        let find = |name: &str| contents.iter().find(|(kind, _)| kind == name).map(|(_, data)| data.as_slice());
        // Prepared before the clipboard is opened.
        let bitmap = find(PNG).and_then(|png| convert_image(png, Encoding::Bmp, None));
        let Some(open) = Open::new(owner) else { return false };
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() }.is_err() {
            return false;
        }
        let mut done = false;
        if let Some(paths) = find(FILES) {
            let paths = String::from_utf8_lossy(paths);
            if plain {
                done = open.set_text(&paths.replace('\n', "\r\n"));
            } else {
                // A header, then each path, each ending in zero, then one more zero.
                let header = DROPFILES {
                    pFiles: size_of::<DROPFILES>() as u32,
                    pt: POINT::default(),
                    fNC: BOOL(0),
                    fWide: BOOL(1),
                };
                // SAFETY: a plain structure read as its bytes.
                let mut data = unsafe {
                    std::slice::from_raw_parts(std::ptr::from_ref(&header).cast::<u8>(), size_of::<DROPFILES>())
                        .to_vec()
                };
                for path in paths.lines() {
                    data.extend(path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
                }
                data.extend([0, 0]);
                done = open.set(CF_HDROP, &data);
            }
        } else if let Some(text) = find(TEXT) {
            done = open.set_text(&String::from_utf8_lossy(text));
            if !plain {
                for name in RICH {
                    if let Some(data) = find(name) {
                        open.set(registered(name), data);
                    }
                }
            }
        } else if let Some(png) = find(PNG) {
            // A picture has no plain form; it goes back as it is.
            done = open.set(registered(PNG), png);
            if let Some((bmp, _)) = &bitmap
                && bmp.len() > 14
            {
                done |= open.set(CF_DIB, &bmp[14..]);
            }
        }
        open.set(registered(&own_marker()), b"1");
        drop(open);
        self.skip_current();
        done
    }
}
