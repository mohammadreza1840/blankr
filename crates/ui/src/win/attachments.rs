//! Embedded pictures and attachment-preserving rich clipboard fragments.

use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::core::w;

use super::super::{Encoding, convert_image};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;

pub(super) struct Picture {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl Picture {
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() > MAX_BYTES {
            return None;
        }
        let (png, (width, height)) = convert_image(data, Encoding::Png, Some((MAX_SIDE, MAX_SIDE)))?;
        let scale = (f64::from(MAX_SIDE) / f64::from(width)).min(f64::from(MAX_SIDE) / f64::from(height)).min(1.0);
        Some(Self {
            png,
            width: (f64::from(width) * scale).round().max(1.0) as u32,
            height: (f64::from(height) * scale).round().max(1.0) as u32,
        })
    }

    /// A picture paragraph followed by ordinary note text. Twips keep its displayed
    /// size independent of monitor resolution; large images keep their aspect ratio.
    pub fn rtf(&self, width: f64, before: bool) -> Vec<u8> {
        let scale = (width.clamp(64.0, 640.0) / f64::from(self.width)).min(640.0 / f64::from(self.height)).min(1.0);
        let goal = |side| (f64::from(side) * scale * 15.0).round().max(1.0) as u32;
        let mut text = format!(
            "{{\\rtf1\\ansi\\deff0{{\\fonttbl{{\\f0 Segoe UI;}}}}{}\\pard\\qc\\sb80\\sa80{{\\pict\\pngblip\\picw{}\\pich{}\\picwgoal{}\\pichgoal{} ",
            if before { "\\par " } else { "" },
            self.width,
            self.height,
            goal(self.width),
            goal(self.height),
        );
        const HEX: &[u8; 16] = b"0123456789abcdef";
        text.reserve(self.png.len() * 2 + 90);
        for byte in &self.png {
            text.push(HEX[(byte >> 4) as usize] as char);
            text.push(HEX[(byte & 15) as usize] as char);
        }
        text.push_str("}\\par\\pard\\plain\\f0\\fs22\\outlinelevel9 }");
        text.into_bytes()
    }
}

/// Read the clipboard without changing its owner or contents. Screenshots generally
/// provide DIB; browsers also publish a registered PNG format with transparency.
pub(super) fn clipboard_picture(owner: HWND) -> Option<Picture> {
    // SAFETY: the clipboard stays open while borrowed handles are read, never freed.
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let result = (|| {
            let png = RegisterClipboardFormatW(w!("PNG"));
            if let Some(picture) = clipboard_bytes(png).and_then(|data| Picture::decode(&data)) {
                return Some(picture);
            }
            for format in [17, 8] {
                // CF_DIBV5, CF_DIB
                if let Some(picture) =
                    clipboard_bytes(format).and_then(|data| bmp_from_dib(&data)).and_then(|data| Picture::decode(&data))
                {
                    return Some(picture);
                }
            }
            let bitmap = HBITMAP(GetClipboardData(2).ok()?.0); // CF_BITMAP
            let data = bitmap_file(bitmap)?;
            Picture::decode(&data)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Native copy/cut publishes RTF for mixed text and attachments. Prefer it to
/// alternate bitmap or plain formats, which would lose other selected content.
pub(super) fn clipboard_note_rtf(owner: HWND) -> Option<Vec<u8>> {
    // SAFETY: copy the borrowed clipboard memory before closing it.
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let result = clipboard_bytes(RegisterClipboardFormatW(w!("Rich Text Format")));
        let _ = CloseClipboard();
        let mut data = result?;
        while data.last() == Some(&0) {
            data.pop();
        }
        (data.starts_with(b"{\\rtf") && blankr_core::rtf::has_attachments(&data)).then_some(data)
    }
}

unsafe fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    // SAFETY: called only while the clipboard is open; copy before unlocking it.
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let length = GlobalSize(memory);
        if length == 0 || length > MAX_BYTES {
            return None;
        }
        let pointer = GlobalLock(memory).cast::<u8>();
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer, length).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

fn bmp_from_dib(dib: &[u8]) -> Option<Vec<u8>> {
    let u16_at = |at| Some(u16::from_le_bytes(dib.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = u32_at(0)? as usize;
    let (bits, colors, masks, entry) = match header {
        12 => (u16_at(10)?, 0, 0, 3),
        40 | 52 | 56 | 108 | 124 => {
            let compression = u32_at(16)?;
            let masks = if header == 40 {
                match compression {
                    3 => 12,
                    6 => 16,
                    _ => 0,
                }
            } else {
                0
            };
            (u16_at(14)?, u32_at(32)? as usize, masks, 4)
        }
        _ => return None,
    };
    let palette = if colors > 0 {
        colors
    } else if bits <= 8 {
        1usize << bits
    } else {
        0
    };
    let offset = header.checked_add(masks)?.checked_add(palette.checked_mul(entry)?)?;
    if offset > dib.len() || dib.len() > MAX_BYTES {
        return None;
    }
    let mut bmp = Vec::with_capacity(dib.len() + 14);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(u32::try_from(dib.len()).ok()? + 14).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&(u32::try_from(offset).ok()? + 14).to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

unsafe fn bitmap_file(bitmap: HBITMAP) -> Option<Vec<u8>> {
    // SAFETY: inspect and copy a clipboard-owned bitmap without deleting it.
    unsafe {
        let mut object = BITMAP::default();
        if GetObjectW(HGDIOBJ(bitmap.0), size_of::<BITMAP>() as i32, Some(std::ptr::from_mut(&mut object).cast())) == 0
            || object.bmWidth <= 0
            || object.bmHeight <= 0
        {
            return None;
        }
        let width = object.bmWidth as usize;
        let height = object.bmHeight as usize;
        let stride = width.checked_mul(3)?.checked_add(3)? & !3;
        let length = stride.checked_mul(height)?;
        if length > MAX_BYTES {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: object.bmWidth,
                biHeight: object.bmHeight,
                biPlanes: 1,
                biBitCount: 24,
                biSizeImage: length as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let mut pixels = vec![0u8; length];
        let lines =
            GetDIBits(dc, bitmap, 0, height as u32, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines != height as i32 {
            return None;
        }
        let header =
            std::slice::from_raw_parts(std::ptr::from_ref(&info.bmiHeader).cast::<u8>(), size_of::<BITMAPINFOHEADER>());
        let mut dib = header.to_vec();
        dib.extend_from_slice(&pixels);
        bmp_from_dib(&dib)
    }
}

#[cfg(test)]
pub(super) fn test_bitmap() -> Vec<u8> {
    let mut dib = vec![0u8; 44];
    dib[..4].copy_from_slice(&40u32.to_le_bytes());
    dib[4..8].copy_from_slice(&1i32.to_le_bytes());
    dib[8..12].copy_from_slice(&1i32.to_le_bytes());
    dib[12..14].copy_from_slice(&1u16.to_le_bytes());
    dib[14..16].copy_from_slice(&24u16.to_le_bytes());
    dib[40..44].copy_from_slice(&[0, 0, 255, 0]);
    bmp_from_dib(&dib).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_dib_headers_keep_palette_and_mask_offsets() {
        let bmp = test_bitmap();
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        let mut dib = bmp[14..].to_vec();
        dib[14..16].copy_from_slice(&8u16.to_le_bytes());
        dib[32..36].copy_from_slice(&2u32.to_le_bytes());
        dib.extend_from_slice(&[0; 8]);
        assert_eq!(u32::from_le_bytes(bmp_from_dib(&dib).unwrap()[10..14].try_into().unwrap()), 62);
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3u32.to_le_bytes());
        dib[32..36].copy_from_slice(&0u32.to_le_bytes());
        dib.extend_from_slice(&[0; 12]);
        assert_eq!(u32::from_le_bytes(bmp_from_dib(&dib).unwrap()[10..14].try_into().unwrap()), 66);
        assert!(bmp_from_dib(&[0; 12]).is_none());
        assert!(bmp_from_dib(&bmp[14..20]).is_none());
    }

    #[test]
    fn large_image_display_preserves_aspect_ratio() {
        let image = Picture { png: vec![1, 2], width: 2000, height: 1000 };
        let rtf = String::from_utf8(image.rtf(400.0, false)).unwrap();
        assert!(rtf.contains("\\picwgoal6000\\pichgoal3000 "));
        assert!(!rtf.contains("\\par "));
        let rtf = String::from_utf8(image.rtf(400.0, true)).unwrap();
        assert!(rtf.contains("\\par "));
    }
}
