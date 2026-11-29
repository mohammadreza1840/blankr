//! The Windows rich edit control, with the few rules both programs want: text reads back
//! with `\n` line breaks, offsets are UTF-16 code units, and pasting brings plain text.

use std::ffi::c_void;
use std::sync::Once;

use blankr_core::editing::{Edit, toggled_box};
use blankr_core::theme::Rgba;
use windows::Win32::Foundation::{HWND, LRESULT, POINT, RECT};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_INSERT, VK_OEM_PLUS};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, PWSTR, w};

use super::window::{self, colorref, create_control, modifiers, send, send_ref, subclass};
use super::wide;

// Messages shared with the plain edit control.
const EM_LINEINDEX: u32 = 0x00BB;
const EM_SCROLLCARET: u32 = 0x00B7;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_CANUNDO: u32 = 0x00C6;
const EM_UNDO: u32 = 0x00C7;
const EM_EMPTYUNDOBUFFER: u32 = 0x00CD;
const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
const EM_SETREADONLY: u32 = 0x00CF;
const EM_POSFROMCHAR: u32 = 0x00D6;
const EM_CHARFROMPOS: u32 = 0x00D7;
const EM_SETRECT: u32 = 0x00B3;
const EM_REDO: u32 = WM_USER + 84;

const PLAIN_UNICODE: usize = 0x0001 | 0x0010;
const CF_UNICODETEXT: usize = 13;
const EVENTS: u32 = ENM_CHANGE | ENM_SELCHANGE | ENM_SCROLL;

/// A colored or emphasised stretch of text.
#[derive(Debug, Clone, Copy)]
pub struct Span {
    pub start: usize,
    pub len: usize,
    pub color: Rgba,
    pub bold: bool,
    pub italic: bool,
}

/// How the current selection looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Format {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// In points.
    pub size: f64,
    pub alignment: super::Align,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Underline,
}

#[derive(Debug, Clone, Copy)]
pub struct RichEdit {
    pub hwnd: HWND,
}

fn load() {
    static LOADED: Once = Once::new();
    LOADED.call_once(|| {
        // SAFETY: a system library, kept loaded for the life of the program.
        if let Err(error) = unsafe { LoadLibraryW(w!("Msftedit.dll")) } {
            eprintln!("Blankr: the text control could not be loaded: {error}");
        }
    });
}

/// Line breaks the way the rest of the program writes them.
fn normalized(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    for &unit in units {
        // Paragraph, soft line and (rare) line-feed breaks.
        out.push(if matches!(unit, 0x0D | 0x0B) { 0x0A } else { unit });
    }
    out
}

struct Reading<'a> {
    data: &'a [u8],
    at: usize,
}

unsafe extern "system" fn read_chunk(cookie: usize, buffer: *mut u8, size: i32, written: *mut i32) -> u32 {
    // SAFETY: `cookie` is the `Reading` passed to EM_STREAMIN, which is still waiting.
    let reading = unsafe { &mut *(cookie as *mut Reading) };
    let count = (reading.data.len() - reading.at).min(size.max(0) as usize);
    // SAFETY: `buffer` holds at least `size` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(reading.data[reading.at..].as_ptr(), buffer, count);
        *written = count as i32;
    }
    reading.at += count;
    0
}

unsafe extern "system" fn write_chunk(cookie: usize, buffer: *mut u8, size: i32, written: *mut i32) -> u32 {
    // SAFETY: `cookie` is the vector passed to EM_STREAMOUT; `buffer` holds `size` bytes.
    unsafe {
        let out = &mut *(cookie as *mut Vec<u8>);
        out.extend_from_slice(std::slice::from_raw_parts(buffer, size.max(0) as usize));
        *written = size;
    }
    0
}

fn char_format(mask: CFM_MASK) -> CHARFORMAT2W {
    let mut format = CHARFORMAT2W::default();
    format.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
    format.Base.dwMask = mask;
    format
}

impl RichEdit {
    /// A multi-line text area.
    pub fn new(parent: HWND) -> RichEdit {
        load();
        let style = (ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL | ES_NOHIDESEL | ES_WANTRETURN) as u32
            | WS_VISIBLE.0
            | WS_VSCROLL.0
            | WS_HSCROLL.0
            | WS_TABSTOP.0
            | WS_CLIPSIBLINGS.0;
        let hwnd = create_control(w!("RICHEDIT50W"), "", style, WINDOW_EX_STYLE::default(), parent);
        let edit = RichEdit { hwnd };
        // Far more than any text file; the default limit is 32,767 characters.
        send(hwnd, EM_EXLIMITTEXT, 0, 0x7FFF_FFFE);
        send(hwnd, EM_SETUNDOLIMIT, 500, 0);
        // Switching fonts for other scripts must not change sizes, which would count as formatting.
        let options = send(hwnd, EM_GETLANGOPTIONS, 0, 0) as u32;
        send(hwnd, EM_SETLANGOPTIONS, 0, (options & !IMF_AUTOFONTSIZEADJUST) as isize);
        send(hwnd, EM_SETEVENTMASK, 0, EVENTS as isize);
        subclass(
            hwnd,
            Box::new(move |_, message, wparam, _| {
                if message == WM_PASTE {
                    edit.paste_plain();
                    return Some(LRESULT(0));
                }
                if message == WM_KEYDOWN {
                    let held = modifiers();
                    let key = wparam.0 as u32;
                    let paste = (held.control && !held.alt && key == u32::from(b'V'))
                        || (held.shift && !held.control && key == u32::from(VK_INSERT.0));
                    if paste {
                        edit.paste_plain();
                        return Some(LRESULT(0));
                    }
                    // The control's own formatting shortcuts, which Blankr doesn't offer.
                    let formatting = [b'E', b'R', b'L', b'J', b'1', b'2', b'5'];
                    if held.control
                        && !held.alt
                        && (formatting.iter().any(|&f| u32::from(f) == key) || key == u32::from(VK_OEM_PLUS.0))
                    {
                        return Some(LRESULT(0));
                    }
                }
                None
            }),
        );
        edit
    }

    /// One style for all the text, as in Notepad. Only while the control is empty.
    pub fn use_plain_text(&self) {
        const EM_SETTEXTMODE: u32 = WM_USER + 89;
        const TM_PLAINTEXT: usize = 1;
        send(self.hwnd, EM_SETTEXTMODE, TM_PLAINTEXT, 0);
    }

    pub fn paste_plain(&self) {
        if !self.read_only() {
            send(self.hwnd, EM_PASTESPECIAL, CF_UNICODETEXT, 0);
        }
    }

    // Text

    pub fn len(&self) -> usize {
        let mut how = GETTEXTLENGTHEX { flags: GTL_NUMCHARS | GTL_PRECISE, codepage: 1200 };
        let result = send(self.hwnd, EM_GETTEXTLENGTHEX, std::ptr::from_mut(&mut how) as usize, 0);
        result.max(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn utf16(&self) -> Vec<u16> {
        let mut buffer = vec![0u16; self.len() + 1];
        let mut how = GETTEXTEX {
            cb: (buffer.len() * 2) as u32,
            flags: GT_DEFAULT,
            codepage: 1200,
            lpDefaultChar: windows::core::PCSTR::null(),
            lpUsedDefChar: std::ptr::null_mut(),
        };
        let copied = send(self.hwnd, EM_GETTEXTEX, std::ptr::from_mut(&mut how) as usize, buffer.as_mut_ptr() as isize);
        buffer.truncate(copied.max(0) as usize);
        normalized(&buffer)
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.utf16())
    }

    /// The text from `start` for `len` units.
    pub fn text_range(&self, start: usize, len: usize) -> String {
        let end = (start + len).min(self.len());
        if end <= start {
            return String::new();
        }
        let mut buffer = vec![0u16; end - start + 1];
        let mut range = TEXTRANGEW {
            chrg: CHARRANGE { cpMin: start as i32, cpMax: end as i32 },
            lpstrText: PWSTR(buffer.as_mut_ptr()),
        };
        let copied = send_ref(self.hwnd, EM_GETTEXTRANGE, 0, &mut range);
        buffer.truncate((copied.max(0) as usize).min(end - start));
        String::from_utf16_lossy(&normalized(&buffer))
    }

    /// Replaces everything with unformatted text in the default style.
    pub fn set_text(&self, text: &str) {
        let lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
        let bytes: Vec<u8> = lines.encode_utf16().flat_map(u16::to_le_bytes).collect();
        self.stream_in(PLAIN_UNICODE, &bytes);
    }

    /// Runs `change` with a read-only control briefly writable: the rich edit control
    /// refuses programmatic changes too.
    fn writable<R>(&self, change: impl FnOnce() -> R) -> R {
        let locked = self.read_only();
        if locked {
            self.set_read_only(false);
        }
        let result = change();
        if locked {
            self.set_read_only(true);
        }
        result
    }

    fn stream_in(&self, format: usize, data: &[u8]) -> bool {
        let mut reading = Reading { data, at: 0 };
        let mut stream = EDITSTREAM {
            dwCookie: std::ptr::from_mut(&mut reading) as usize,
            dwError: 0,
            pfnCallback: Some(read_chunk),
        };
        self.writable(|| send_ref(self.hwnd, EM_STREAMIN, format, &mut stream));
        let error = stream.dwError;
        self.empty_undo();
        error == 0
    }

    /// Replaces everything with a rich text document. False if it isn't one.
    pub fn set_rtf(&self, rtf: &[u8]) -> bool {
        self.stream_in(SF_RTF as usize, rtf)
    }

    pub fn rtf(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut stream = EDITSTREAM {
            dwCookie: std::ptr::from_mut(&mut out) as usize,
            dwError: 0,
            pfnCallback: Some(write_chunk),
        };
        send_ref(self.hwnd, EM_STREAMOUT, SF_RTF as usize, &mut stream);
        let error = stream.dwError;
        while out.last() == Some(&0) {
            out.pop();
        }
        (error == 0 && !out.is_empty()).then_some(out)
    }

    // Selection and editing

    /// Start and length.
    pub fn selection(&self) -> (usize, usize) {
        let mut range = CHARRANGE::default();
        send_ref(self.hwnd, EM_EXGETSEL, 0, &mut range);
        // "Everything" is reported as an end of -1 or one past the last character.
        let length = self.len();
        let start = (range.cpMin.max(0) as usize).min(length);
        let end = if range.cpMax < 0 { length } else { (range.cpMax as usize).min(length) };
        (start, end.saturating_sub(start))
    }

    pub fn set_selection(&self, start: usize, len: usize) {
        let mut range = CHARRANGE { cpMin: start as i32, cpMax: (start + len) as i32 };
        send_ref(self.hwnd, EM_EXSETSEL, 0, &mut range);
    }

    pub fn select_all(&self) {
        let mut range = CHARRANGE { cpMin: 0, cpMax: -1 };
        send_ref(self.hwnd, EM_EXSETSEL, 0, &mut range);
    }

    /// Replaces the selection, as typing would, so it can be undone.
    pub fn insert(&self, text: &str) {
        let units = wide(&text.replace('\n', "\r"));
        send(self.hwnd, EM_REPLACESEL, 1, units.as_ptr() as isize);
    }

    pub fn apply(&self, edit: &Edit) {
        self.set_selection(edit.start, edit.len);
        self.insert(&edit.insert);
        self.set_selection(edit.caret, 0);
    }

    pub fn can_undo(&self) -> bool {
        send(self.hwnd, EM_CANUNDO, 0, 0) != 0
    }

    pub fn undo(&self) {
        send(self.hwnd, EM_UNDO, 0, 0);
    }

    pub fn redo(&self) {
        send(self.hwnd, EM_REDO, 0, 0);
    }

    pub fn empty_undo(&self) {
        send(self.hwnd, EM_EMPTYUNDOBUFFER, 0, 0);
    }

    pub fn copy(&self) {
        send(self.hwnd, WM_COPY, 0, 0);
    }

    pub fn cut(&self) {
        send(self.hwnd, WM_CUT, 0, 0);
    }

    pub fn read_only(&self) -> bool {
        // SAFETY: a query.
        unsafe { GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32 & ES_READONLY as u32 != 0 }
    }

    pub fn set_read_only(&self, read_only: bool) {
        send(self.hwnd, EM_SETREADONLY, usize::from(read_only), 0);
    }

    // Lines and positions

    fn document(&self) -> Option<ITextDocument> {
        let mut raw: *mut c_void = std::ptr::null_mut();
        send_ref(self.hwnd, EM_GETOLEINTERFACE, 0, &mut raw);
        if raw.is_null() {
            return None;
        }
        // SAFETY: the control returned a new reference to its IRichEditOle.
        let ole = unsafe { IRichEditOle::from_raw(raw) };
        ole.cast().ok()
    }

    /// The paragraph holding `at`: where it starts, and its text with its line break.
    pub fn line_at(&self, at: usize) -> (usize, String) {
        const PARAGRAPH: i32 = 4;
        let at = at.min(self.len()) as i32;
        let bounds = self.document().and_then(|document| {
            // SAFETY: a range of this control's document.
            unsafe {
                let range = document.Range(at, at).ok()?;
                range.Expand(PARAGRAPH).ok()?;
                Some((range.GetStart().ok()?, range.GetEnd().ok()?))
            }
        });
        match bounds {
            // The empty line after the last line break has no paragraph of its own.
            Some((start, end)) if start <= at => {
                let (start, end) = (start as usize, end as usize);
                (start, self.text_range(start, end.saturating_sub(start)))
            }
            _ => (at as usize, String::new()),
        }
    }

    pub fn line_count(&self) -> usize {
        send(self.hwnd, EM_GETLINECOUNT, 0, 0).max(0) as usize
    }

    pub fn first_visible_line(&self) -> usize {
        send(self.hwnd, EM_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize
    }

    /// Where a displayed line starts.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        usize::try_from(send(self.hwnd, EM_LINEINDEX, line, 0)).ok()
    }

    pub fn line_of(&self, at: usize) -> usize {
        send(self.hwnd, EM_EXLINEFROMCHAR, 0, at as isize).max(0) as usize
    }

    /// The top left of a character, in the control's pixels.
    pub fn position(&self, at: usize) -> POINT {
        let mut point = POINT::default();
        send(self.hwnd, EM_POSFROMCHAR, std::ptr::from_mut(&mut point) as usize, at as isize);
        point
    }

    pub fn character_near(&self, mut point: POINT) -> usize {
        send(self.hwnd, EM_CHARFROMPOS, 0, std::ptr::from_mut(&mut point) as isize).max(0) as usize
    }

    /// Ticks or unticks the checkbox under a click. False if there is none there.
    pub fn toggle_checkbox_at(&self, point: POINT) -> bool {
        if self.read_only() {
            return false;
        }
        let near = self.character_near(point);
        for at in [near, near.saturating_sub(1)] {
            let Some(c) = self.text_range(at, 1).chars().next() else { continue };
            let Some(other) = toggled_box(c) else { continue };
            let (left, right) = (self.position(at), self.position(at + 1));
            let width = if right.y == left.y { right.x - left.x } else { 0 }.max(8);
            let below = self.line_start(self.line_of(at) + 1).map(|next| self.position(next).y - left.y);
            let height = below.filter(|h| *h > 0).unwrap_or(width * 2);
            if (left.x..left.x + width).contains(&point.x) && (left.y..left.y + height).contains(&point.y) {
                let selection = self.selection();
                self.set_selection(at, 1);
                self.insert(&other.to_string());
                self.set_selection(selection.0, selection.1);
                return true;
            }
        }
        false
    }

    pub fn scroll_to_caret(&self) {
        send(self.hwnd, EM_SCROLLCARET, 0, 0);
    }

    pub fn scroll_to_start(&self) {
        self.set_selection(0, 0);
        send(self.hwnd, WM_VSCROLL, SB_TOP.0 as usize, 0);
        send(self.hwnd, WM_HSCROLL, SB_LEFT.0 as usize, 0);
    }

    /// The next match after (or before) `from`.
    pub fn find(&self, needle: &str, from: usize, down: bool, match_case: bool, whole: bool) -> Option<(usize, usize)> {
        if needle.is_empty() {
            return None;
        }
        let units = wide(needle);
        let flags = usize::from(down) | if whole { 2 } else { 0 } | if match_case { 4 } else { 0 };
        let mut search = FINDTEXTEXW {
            chrg: CHARRANGE { cpMin: from as i32, cpMax: if down { -1 } else { 0 } },
            lpstrText: PCWSTR(units.as_ptr()),
            chrgText: CHARRANGE::default(),
        };
        if send_ref(self.hwnd, EM_FINDTEXTEXW, flags, &mut search) < 0 {
            return None;
        }
        let found = search.chrgText;
        Some((found.cpMin as usize, (found.cpMax - found.cpMin) as usize))
    }

    // Appearance

    /// For a control used only to convert text: unseen, and silent.
    pub fn detach(&self) {
        send(self.hwnd, EM_SETEVENTMASK, 0, 0);
        window::show(self.hwnd, false);
    }

    pub fn set_background(&self, background: Rgba) {
        send(self.hwnd, EM_SETBKGNDCOLOR, 0, colorref(background).0 as isize);
        window::style_scrollbars(self.hwnd);
    }

    /// The background, and the color of all text.
    pub fn set_colors(&self, text: Rgba, background: Rgba) {
        self.set_background(background);
        let mut format = char_format(CFM_COLOR);
        format.Base.crTextColor = colorref(text);
        self.quietly(|| {
            send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_ALL as usize, &mut format);
            send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_DEFAULT as usize, &mut format);
        });
    }

    /// Puts all text, and what is typed next, in one plain style.
    pub fn set_base_style(&self, face: &str, points: f64, color: Rgba) {
        let mut format = char_format(CFM_FACE | CFM_SIZE | CFM_COLOR | CFM_BOLD | CFM_ITALIC | CFM_UNDERLINE | CFM_STRIKEOUT);
        format.Base.yHeight = (points * 20.0).round() as i32;
        format.Base.crTextColor = colorref(color);
        for (slot, unit) in format.Base.szFaceName.iter_mut().zip(face.encode_utf16().take(31)) {
            *slot = unit;
        }
        self.quietly(|| {
            send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_ALL as usize, &mut format);
            send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_DEFAULT as usize, &mut format);
        });
    }

    /// Changes appearance without reporting an edit or adding to the undo history.
    fn quietly(&self, change: impl FnOnce()) {
        const SUSPEND: i32 = -9_999_995;
        const RESUME: i32 = -9_999_994;
        let document = self.document();
        let events = send(self.hwnd, EM_SETEVENTMASK, 0, 0);
        // SAFETY: matched calls on this control's document.
        unsafe {
            if let Some(document) = &document {
                let _ = document.Undo(SUSPEND);
                let _ = document.Freeze();
            }
            self.writable(change);
            if let Some(document) = &document {
                let _ = document.Unfreeze();
                let _ = document.Undo(RESUME);
            }
        }
        send(self.hwnd, EM_SETEVENTMASK, 0, events);
    }

    /// Colors code. Only appearance changes; the characters are left exactly as they are.
    pub fn highlight(&self, base: Rgba, spans: &[Span]) {
        let Some(document) = self.document() else { return };
        let length = self.len();
        let style = |start: usize, end: usize, color: Rgba, bold: bool, italic: bool| {
            // SAFETY: a range inside this control's document; -1 means true.
            unsafe {
                let Ok(range) = document.Range(start as i32, end as i32) else { return };
                let Ok(font) = range.GetFont() else { return };
                let _ = font.SetForeColor(colorref(color).0 as i32);
                let _ = font.SetBold(if bold { -1 } else { 0 });
                let _ = font.SetItalic(if italic { -1 } else { 0 });
            }
        };
        self.quietly(|| {
            style(0, length, base, false, false);
            for span in spans {
                if span.start + span.len > length {
                    break;
                }
                style(span.start, span.start + span.len, span.color, span.bold, span.italic);
            }
        });
    }

    pub fn format(&self) -> Format {
        let mut chars = char_format(CFM_BOLD | CFM_ITALIC | CFM_UNDERLINE | CFM_SIZE);
        send_ref(self.hwnd, EM_GETCHARFORMAT, SCF_SELECTION as usize, &mut chars);
        let mut paragraph = PARAFORMAT2::default();
        paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        send_ref(self.hwnd, EM_GETPARAFORMAT, 0, &mut paragraph);
        let effects = chars.Base.dwEffects.0;
        Format {
            bold: effects & CFM_BOLD.0 != 0,
            italic: effects & CFM_ITALIC.0 != 0,
            underline: effects & CFM_UNDERLINE.0 != 0,
            size: f64::from(chars.Base.yHeight) / 20.0,
            alignment: match paragraph.Base.wAlignment {
                PFA_CENTER => super::Align::Center,
                PFA_RIGHT => super::Align::Right,
                _ => super::Align::Left,
            },
        }
    }

    /// Switches bold, italic or underline for the selection (or what is typed next).
    pub fn toggle(&self, style: Style) {
        let mask = match style {
            Style::Bold => CFM_BOLD,
            Style::Italic => CFM_ITALIC,
            Style::Underline => CFM_UNDERLINE,
        };
        let mut format = char_format(mask);
        send_ref(self.hwnd, EM_GETCHARFORMAT, SCF_SELECTION as usize, &mut format);
        // The effect bits have the same values as the mask bits.
        let on = format.Base.dwEffects.0 & mask.0 != 0;
        let mut change = char_format(mask);
        change.Base.dwEffects = CFE_EFFECTS(if on { 0 } else { mask.0 });
        send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_SELECTION as usize, &mut change);
    }

    /// Makes the selection bigger or smaller by whole points.
    pub fn grow_font(&self, points: i32) {
        let current = self.format().size.round() as i32;
        if self.selection().1 == 0 {
            let mut change = char_format(CFM_SIZE);
            change.Base.yHeight = (current + points).clamp(8, 96) * 20;
            send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_SELECTION as usize, &mut change);
        } else {
            // Each run keeps its own size relative to the others.
            send(self.hwnd, EM_SETFONTSIZE, points as isize as usize, 0);
        }
    }

    pub fn set_alignment(&self, alignment: super::Align) {
        let mut paragraph = PARAFORMAT2::default();
        paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        paragraph.Base.dwMask = PFM_ALIGNMENT;
        paragraph.Base.wAlignment = match alignment {
            super::Align::Left => PFA_LEFT,
            super::Align::Center => PFA_CENTER,
            super::Align::Right => PFA_RIGHT,
        };
        send_ref(self.hwnd, EM_SETPARAFORMAT, 0, &mut paragraph);
    }

    /// Prose wraps at the window's edge; code keeps its lines and scrolls sideways.
    pub fn set_wrapping(&self, wraps: bool) {
        send(self.hwnd, EM_SETTARGETDEVICE, 0, isize::from(!wraps));
    }

    pub fn set_zoom(&self, factor: f64) {
        let thousandths = (factor * 1000.0).round().clamp(100.0, 8000.0);
        send(self.hwnd, EM_SETZOOM, thousandths as usize, 1000);
    }

    /// Space between the control's edges and the text, in pixels. Set again after resizing.
    pub fn set_padding(&self, left: i32, top: i32, right: i32, bottom: i32) {
        let (width, height) = window::client_size(self.hwnd);
        let mut area =
            RECT { left, top, right: (width - right).max(left + 1), bottom: (height - bottom).max(top + 1) };
        send_ref(self.hwnd, EM_SETRECT, 0, &mut area);
    }

    pub fn set_spellcheck(&self, on: bool) {
        if on {
            send(self.hwnd, EM_SETEDITSTYLE, SES_USECTF as usize, SES_USECTF as isize);
        }
        let options = send(self.hwnd, EM_GETLANGOPTIONS, 0, 0) as u32;
        let wanted = if on { options | IMF_SPELLCHECKING } else { options & !IMF_SPELLCHECKING };
        send(self.hwnd, EM_SETLANGOPTIONS, 0, wanted as isize);
    }
}
