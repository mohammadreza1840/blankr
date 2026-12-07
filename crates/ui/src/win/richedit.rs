//! The Windows rich edit control, with the few rules both programs want: text reads back
//! with `\n` line breaks, offsets are UTF-16 code units, and pasting brings plain text.

use std::ffi::c_void;
use std::sync::Once;

use blankr_core::editing::{Edit, checklist_from_markdown, checklist_to_markdown, toggled_box};
use blankr_core::note_paste;
use blankr_core::theme::{NOTE_FONT_SIZE, Rgba};
use windows::Win32::Foundation::{HWND, LRESULT, POINT, RECT};
use windows::Win32::Globalization::{
    C2_LEFTTORIGHT, C2_RIGHTTOLEFT, CT_CTYPE2, GetStringTypeW, SCRIPT_CONTROL, SCRIPT_ITEM, SCRIPT_STATE, ScriptItemize,
};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DELETE, VK_INSERT, VK_OEM_PLUS};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, PWSTR, w};

use super::wide;
use super::window::{self, colorref, create_control, modifiers, send, send_ref, subclass};

#[path = "attachments.rs"]
mod attachments;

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
    /// A multiple of single line spacing.
    pub line_spacing: f64,
    pub mixed_line_spacing: bool,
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
            eprintln!("{}: the text control could not be loaded: {error}", crate::product().name);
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

/// Native bidi classes, rather than script ranges: punctuation and digits are not strong.
fn paragraph_is_rtl(units: &[u16]) -> bool {
    if units.is_empty() {
        return false;
    }
    let mut classes = vec![0u16; units.len()];
    // SAFETY: the output has one slot for every input UTF-16 code unit.
    if unsafe { GetStringTypeW(CT_CTYPE2, units, classes.as_mut_ptr()) }.is_err() {
        return false;
    }
    let mut at = 0;
    while at < units.len() {
        let direction = if (0xD800..=0xDBFF).contains(&units[at])
            && units.get(at + 1).is_some_and(|unit| (0xDC00..=0xDFFF).contains(unit))
        {
            // NLS classifies surrogate halves as LTR, even for emoji. Uniscribe
            // understands the scalar and distinguishes strong letters from neutrals/digits.
            let direction = supplementary_direction([units[at], units[at + 1]]);
            at += 1;
            direction
        } else if (0xD800..=0xDFFF).contains(&units[at]) {
            None
        } else {
            match u32::from(classes[at]) {
                C2_LEFTTORIGHT => Some(false),
                C2_RIGHTTOLEFT => Some(true),
                _ => None,
            }
        };
        if let Some(rtl) = direction {
            return rtl;
        }
        at += 1;
    }
    false
}

fn supplementary_direction(pair: [u16; 2]) -> Option<bool> {
    // Probe opposite contexts with native Unicode bidi resolution. A strong scalar
    // takes the following space with it; numbers do not, and supported marks/neutrals
    // follow the preceding context. Checking the scalar's parity also excludes AN digits.
    // As with NLS, the Unicode data and script coverage come from the installed Windows.
    for (rtl, before, after, base) in [(false, 0x05D0, 0x0041, 1), (true, 0x0041, 0x05D0, 0)] {
        let probe = [before, pair[0], pair[1], 0x0020, after];
        let control = SCRIPT_CONTROL::default();
        let state = SCRIPT_STATE { _bitfield: base };
        let mut items = [SCRIPT_ITEM::default(); 6];
        let mut count = 0;
        // SAFETY: all buffers are valid; at most five runs plus the terminal item fit.
        unsafe { ScriptItemize(&probe, Some(&control), Some(&state), &mut items, &mut count).ok()? };
        let parity = |at| {
            items[..count as usize]
                .iter()
                .rev()
                .find(|item| item.iCharPos <= at)
                .map(|item| item.a.s._bitfield & 1 != 0)
        };
        if parity(1) == Some(rtl) && parity(3) == Some(rtl) {
            return Some(rtl);
        }
    }
    None
}

/// Inclusive changed positions expand to whole logical paragraphs. A soft line break
/// (VT) and visual wrapping do not start a paragraph; an ending CR leaves a blank one.
fn direction_paragraphs(units: &[u16], start: usize, end: usize) -> Vec<(usize, usize)> {
    let (start, end) = (start.min(end).min(units.len()), start.max(end).min(units.len()));
    let is_break = |unit: &u16| matches!(*unit, 0x0D | 0x0A | 0x2029);
    let mut at = units[..start].iter().rposition(is_break).map_or(0, |at| at + 1);
    let mut paragraphs = Vec::new();
    loop {
        let stop = units[at..].iter().position(is_break).map_or(units.len(), |offset| at + offset);
        paragraphs.push((at, stop));
        if stop > end || stop == units.len() {
            break;
        }
        at = stop + 1;
    }
    paragraphs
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

// RTF uses signed UTF-16 units, including surrogate pairs for supplementary characters.
fn rtf_text(out: &mut String, text: &str) {
    for unit in text.encode_utf16() {
        match unit {
            10 => out.push_str("\\par "),
            9 => out.push_str("\\tab "),
            92 | 123 | 125 => {
                out.push('\\');
                out.push(char::from_u32(unit as u32).unwrap());
            }
            32..=126 => out.push(char::from_u32(unit as u32).unwrap()),
            _ => out.push_str(&format!("\\u{}?", unit as i16)),
        }
    }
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
                if matches!(message, WM_COPY | WM_CUT) && edit.copy_checklist(message == WM_CUT) {
                    return Some(LRESULT(0));
                }
                if message == WM_KEYDOWN {
                    let held = modifiers();
                    let key = wparam.0 as u32;
                    let copy = held.control && !held.alt && (key == u32::from(b'C') || key == u32::from(VK_INSERT.0));
                    let cut = (held.control && !held.alt && key == u32::from(b'X'))
                        || (held.shift && !held.control && key == u32::from(VK_DELETE.0));
                    if (copy || cut) && edit.copy_checklist(cut) {
                        return Some(LRESULT(0));
                    }
                    let paste = (held.control && !held.alt && key == u32::from(b'V'))
                        || (held.shift && !held.control && key == u32::from(VK_INSERT.0));
                    if paste {
                        edit.paste_plain();
                        return Some(LRESULT(0));
                    }
                    // The control's own formatting shortcuts, which these apps don't offer.
                    let formatting = *b"ERLJ125";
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

    /// Notes exchange checklist prefixes with Markdown; source editors keep literal text.
    pub fn set_checklist_clipboard(&self, enabled: bool) {
        // SAFETY: the property is a boolean marker, never dereferenced.
        unsafe {
            if enabled {
                let _ = SetPropW(
                    self.hwnd,
                    w!("Blankr.ChecklistClipboard"),
                    Some(windows::Win32::Foundation::HANDLE(std::ptr::dangling_mut())),
                );
            } else {
                let _ = RemovePropW(self.hwnd, w!("Blankr.ChecklistClipboard"));
            }
        }
    }

    fn checklist_clipboard(&self) -> bool {
        // SAFETY: a query of this control's boolean marker.
        unsafe { !GetPropW(self.hwnd, w!("Blankr.ChecklistClipboard")).is_invalid() }
    }

    /// Rich note editors render pasted Markdown headings; Quick Notes stays plain text.
    pub fn set_markdown_paste(&self, enabled: bool) {
        // SAFETY: the property is a boolean marker, never dereferenced.
        unsafe {
            if enabled {
                let _ = SetPropW(
                    self.hwnd,
                    w!("Blankr.MarkdownPaste"),
                    Some(windows::Win32::Foundation::HANDLE(std::ptr::dangling_mut())),
                );
            } else {
                let _ = RemovePropW(self.hwnd, w!("Blankr.MarkdownPaste"));
            }
        }
    }

    pub fn paste_plain(&self) {
        if self.read_only() {
            return;
        }
        // Rich fragments keep mixed image/text selections and named file links
        // intact after native copy/cut. Ordinary text still follows note paste rules.
        if self.accepts_attachments()
            && let Some(rtf) = attachments::clipboard_note_rtf(self.hwnd)
            && self.paste_attachment_rtf(&rtf)
        {
            return;
        }
        // Notes accept screenshots before looking at a clipboard's alternate text.
        if self.accepts_attachments()
            && let Some(picture) = attachments::clipboard_picture(self.hwnd)
        {
            self.insert_picture(&picture);
            return;
        }
        if self.checklist_clipboard()
            && let Some(text) = window::clipboard_text(self.hwnd)
        {
            self.insert_plain(&text);
            return;
        }
        send(self.hwnd, EM_PASTESPECIAL, CF_UNICODETEXT, 0);
    }

    fn accepts_attachments(&self) -> bool {
        // SAFETY: a boolean marker set only on the main rich note editor.
        unsafe { !GetPropW(self.hwnd, w!("Blankr.MarkdownPaste")).is_invalid() }
    }

    fn paste_attachment_rtf(&self, data: &[u8]) -> bool {
        if self.read_only() || !self.accepts_attachments() || !blankr_core::rtf::has_attachments(data) {
            return false;
        }
        self.insert_note_rtf(data);
        true
    }

    /// Inserts a static picture in a note, embedded in its saved RTF.
    pub fn insert_image_file(&self, path: &std::path::Path) -> std::io::Result<()> {
        if self.read_only() || !self.accepts_attachments() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "this document cannot attach pictures",
            ));
        }
        if std::fs::metadata(path)?.len() > 64 * 1024 * 1024 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the picture is too large"));
        }
        let data = std::fs::read(path)?;
        let picture = attachments::Picture::decode(&data)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "this picture could not be read"))?;
        self.insert_picture(&picture);
        Ok(())
    }

    fn insert_picture(&self, picture: &attachments::Picture) {
        const EM_GETRECT: u32 = 0x00B2;
        let mut rect = RECT::default();
        send_ref(self.hwnd, EM_GETRECT, 0, &mut rect);
        let width = f64::from((rect.right - rect.left - 16).max(64)) / window::dpi_scale(self.hwnd);
        let (start, _) = self.selection();
        let before = start > 0 && self.text_range(start - 1, 1) != "\n";
        self.insert_rtf(&picture.rtf(width, before));
        self.scroll_to_caret();
    }

    /// Inserts a generated note fragment with automatic colors resolved for the
    /// active theme. Attachments and links share the native paste/undo operation.
    pub fn insert_note_rtf(&self, data: &[u8]) {
        if !self.read_only() && self.accepts_attachments() {
            self.insert_rtf(data);
            self.scroll_to_caret();
        }
    }

    fn insert_plain(&self, text: &str) {
        // SAFETY: a query of this control's boolean marker.
        if unsafe { !GetPropW(self.hwnd, w!("Blankr.MarkdownPaste")).is_invalid() } && self.insert_markdown(text) {
            return;
        }
        let text = if self.checklist_clipboard() { checklist_from_markdown(text) } else { text.to_owned() };
        self.replace_selection(&text.replace("\r\n", "\n").replace('\r', "\n"));
    }

    fn insert_markdown(&self, source: &str) -> bool {
        let paste = note_paste::parse(source);
        if paste.headings.is_empty() {
            return false;
        }
        let (start, selected) = self.selection();
        // A heading is a paragraph: keep surrounding text and its style outside the block.
        let before = start > 0 && self.text_range(start - 1, 1) != "\n";
        let end = start + selected;
        let after = end < self.len() && self.text_range(end, 1) != "\n" && !paste.text.ends_with('\n');
        let inserted = format!("{}{}{}", if before { "\n" } else { "" }, paste.text, if after { "\n" } else { "" });
        let length = blankr_core::text::utf16_len(&inserted);
        let mut rtf = String::from("{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Segoe UI;}}\\uc1 ");
        if before {
            rtf.push_str("\\par ");
        }
        let mut at = 0;
        for line in paste.text.split_inclusive('\n').chain(paste.text.is_empty().then_some("")) {
            let heading =
                paste.headings.iter().find(|heading| heading.start <= at && at <= heading.start + heading.len);
            rtf.push_str("\\pard\\plain\\f0");
            if paragraph_is_rtl(&line.encode_utf16().collect::<Vec<_>>()) {
                rtf.push_str("\\rtlpar\\qr");
            } else {
                rtf.push_str("\\ltrpar\\ql");
            }
            let (scale, before, after, level) = heading.map_or((1.0, 0.0, 0.0, 9), |heading| {
                (heading.font_scale(), heading.space_before(), heading.space_after(), heading.level - 1)
            });
            rtf.push_str(&format!(
                "\\fs{}\\sb{}\\sa{}\\outlinelevel{} ",
                (NOTE_FONT_SIZE * scale * 2.0).round() as i32,
                (NOTE_FONT_SIZE * before * 20.0).round() as i32,
                (NOTE_FONT_SIZE * after * 20.0).round() as i32,
                level
            ));
            if heading.is_some() {
                rtf.push_str("\\b\\keepn ");
            }
            rtf_text(&mut rtf, line);
            at += blankr_core::text::utf16_len(line);
        }
        if after {
            rtf.push_str("\\par ");
        }
        if inserted.ends_with('\n') {
            rtf.push_str("\\pard\\plain\\f0\\fs22\\outlinelevel9 ");
        }
        rtf.push('}');
        let collection = self.document().filter(|document| unsafe { document.BeginEditCollection().is_ok() });
        self.insert_rtf(rtf.as_bytes());
        // Selection streaming keeps the destination's final paragraph properties.
        // Set that paragraph explicitly when the fragment has no terminal break.
        if !inserted.ends_with('\n') {
            let line_at = paste.text.rfind('\n').map_or(0, |at| blankr_core::text::utf16_len(&paste.text[..at + 1]));
            let heading = paste
                .headings
                .iter()
                .find(|heading| heading.start <= line_at && line_at <= heading.start + heading.len);
            self.set_selection(start + length, 0);
            if let Some(document) = self.document() {
                unsafe {
                    if let Ok(range) = document.Range((start + length) as i32, (start + length) as i32)
                        && let Ok(para) = range.GetPara()
                    {
                        let _ = para.SetSpaceBefore(heading.map_or(0.0, |h| NOTE_FONT_SIZE * h.space_before()) as f32);
                        let _ = para.SetSpaceAfter(heading.map_or(0.0, |h| NOTE_FONT_SIZE * h.space_after()) as f32);
                        let _ = para.SetKeepWithNext(if heading.is_some() { -1 } else { 0 });
                    }
                }
            }
        }
        self.set_selection(start + length, 0);
        if let Some(document) = collection {
            unsafe {
                let _ = document.EndEditCollection();
            }
        }
        self.scroll_to_caret();
        true
    }

    /// Return at the end of a pasted heading starts an ordinary body paragraph.
    pub fn insert_heading_break(&self) -> bool {
        let (start, length) = self.selection();
        if self.read_only() || length != 0 {
            return false;
        }
        let mut paragraph = PARAFORMAT2::default();
        paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        send_ref(self.hwnd, EM_GETPARAFORMAT, 0, &mut paragraph);
        let (line_start, line) = self.line_at(start);
        // Unstyled RichEdit paragraphs can report outline level zero too.
        // Pasted headings also carry spacing and bold type; body paragraphs do not.
        if paragraph.bOutlineLevel >= 6
            || paragraph.dySpaceBefore <= 0
            || !self.format().bold
            || start != line_start + blankr_core::text::utf16_len(line.trim_end_matches('\n'))
        {
            return false;
        }
        self.insert_rtf(
            b"{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Segoe UI;}}\\par\\pard\\plain\\f0\\fs22\\outlinelevel9 }",
        );
        self.scroll_to_caret();
        true
    }

    // Selection streaming records mixed scripts as one native paste operation.
    fn replace_selection(&self, text: &str) {
        let mut rtf = String::from("{\\rtf1\\ansi\\uc1 ");
        rtf_text(&mut rtf, text);
        rtf.push('}');
        self.insert_rtf(rtf.as_bytes());
    }

    fn insert_rtf(&self, data: &[u8]) {
        // RTF's \plain resets foreground color to Windows' automatic black.
        // Resolve every reset against the app's current theme before insertion,
        // including when a restored document has left the control default stale.
        let color = window::themed(blankr_core::theme::TEXT);
        let data = blankr_core::rtf::with_default_color(data, color);
        // RichEdit uses its control default for the empty final paragraph and
        // subsequent typing, even when the fragment supplies a trailing style.
        let mut format = char_format(CFM_COLOR);
        format.Base.crTextColor = colorref(color);
        self.quietly(|| {
            send_ref(self.hwnd, EM_SETCHARFORMAT, SCF_DEFAULT as usize, &mut format);
        });
        let mut reading = Reading { data: &data, at: 0 };
        let mut stream = EDITSTREAM {
            dwCookie: std::ptr::from_mut(&mut reading) as usize,
            dwError: 0,
            pfnCallback: Some(read_chunk),
        };
        send_ref(self.hwnd, EM_STREAMIN, (SF_RTF | SFF_SELECTION) as usize, &mut stream);
    }
    fn markdown_selection(&self) -> Option<String> {
        if !self.checklist_clipboard() || self.selection_has_attachments() {
            return None;
        }
        let (start, len) = self.selection();
        if len == 0 {
            return None;
        }
        let text = self.visible_text_range(start, len);
        let markdown = checklist_to_markdown(&text);
        (markdown != text).then_some(markdown)
    }

    fn copy_checklist(&self, cut: bool) -> bool {
        if cut && self.read_only() {
            return false;
        }
        let Some(markdown) = self.markdown_selection() else { return false };
        if window::set_clipboard_text(self.hwnd, &markdown.replace('\n', "\r\n")) && cut {
            self.replace_selection("");
        }
        true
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
        normalized(&self.raw_utf16())
    }

    // Keep paragraph CRs distinct from soft line breaks when inspecting native formatting.
    fn raw_utf16(&self) -> Vec<u16> {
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
        buffer
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.utf16())
    }

    /// User-facing plain text. Unlike `text`, this omits hidden field instructions.
    /// Its offsets must not be used as native RichEdit character positions.
    pub fn visible_text(&self) -> String {
        self.visible_text_range(0, self.len())
    }

    /// Visible text in a range addressed with native UTF-16 positions.
    pub fn visible_text_range(&self, start: usize, len: usize) -> String {
        let end = start.saturating_add(len).min(self.len());
        if end <= start {
            return String::new();
        }
        let visible = self.document().and_then(|document| {
            // SAFETY: this is an in-bounds range of this control's document.
            unsafe {
                let range = document.Range(start as i32, end as i32).ok()?.cast::<ITextRange2>().ok()?;
                range.GetText2(tomNoHidden.0).ok().map(|text| text.to_string())
            }
        });
        visible.map_or_else(|| self.text_range(start, len), |text| text.replace(['\r', '\u{000b}'], "\n"))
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
        self.stream_out_rtf(SF_RTF as usize)
    }

    fn stream_out_rtf(&self, format: usize) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut stream =
            EDITSTREAM { dwCookie: std::ptr::from_mut(&mut out) as usize, dwError: 0, pfnCallback: Some(write_chunk) };
        send_ref(self.hwnd, EM_STREAMOUT, format, &mut stream);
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

    /// Native copy must retain selected pictures and embedded objects.
    pub fn selection_has_objects(&self) -> bool {
        let (_, len) = self.selection();
        if len == 0 {
            return false;
        }
        // RichEdit's inline pictures need not appear in IRichEditOle's object
        // collection, but selection streaming always includes their pict data.
        self.stream_out_rtf((SF_RTF | SFF_SELECTION) as usize)
            .as_deref()
            .is_some_and(blankr_core::rtf::has_embedded_objects)
    }

    /// Native copy keeps image data and named hyperlink targets together.
    pub fn selection_has_attachments(&self) -> bool {
        if self.selection().1 == 0 {
            return false;
        }
        self.stream_out_rtf((SF_RTF | SFF_SELECTION) as usize).as_deref().is_some_and(blankr_core::rtf::has_attachments)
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
        let mut format =
            char_format(CFM_FACE | CFM_SIZE | CFM_COLOR | CFM_BOLD | CFM_ITALIC | CFM_UNDERLINE | CFM_STRIKEOUT);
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
            line_spacing: match paragraph.bLineSpacingRule {
                1 => 1.5,
                2 => 2.0,
                5 => f64::from(paragraph.dyLineSpacing) / 20.0,
                _ => 1.0,
            },
            mixed_line_spacing: (paragraph.Base.dwMask & PFM_LINESPACING).0 == 0,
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

    /// Uses the first strong native Unicode bidi class in each affected paragraph.
    /// `start..=end` is the changed UTF-16 range, including a deletion's insertion point.
    /// Left/right alignment follows direction; explicit Center/Justify remains unchanged.
    pub fn set_auto_direction(&self, start: usize, end: usize) {
        // PFE_RTLPARA is the high word of PFM_RTLPARA (not exported by windows-rs).
        const PFE_RTLPARA: u16 = (PFM_RTLPARA.0 >> 16) as u16;
        let Some(document) = self.document() else { return };
        let units = self.raw_utf16();
        let mut changes = Vec::new();
        for (at, stop) in direction_paragraphs(&units, start, end) {
            let rtl = paragraph_is_rtl(&units[at..stop]);
            // Inspect an independent insertion-point range, without moving the user's caret.
            // SAFETY: all positions are inside this control's unchanged UTF-16 text.
            let current = unsafe {
                (|| {
                    let para = document.Range(at as i32, at as i32)?.GetPara()?.cast::<ITextPara2>()?;
                    let (mut effects, mut mask) = (0, 0);
                    para.GetEffects(&mut effects, &mut mask)?;
                    Ok::<_, windows::core::Error>((effects, mask, para.GetAlignment()?))
                })()
            };
            let Ok((effects, mask, alignment)) = current else { continue };
            // Preserve Center, Justify and any document-specific alignment. Only the
            // ordinary Left/Right choices serve as the automatic paragraph edge.
            let automatic = alignment == tomAlignLeft.0 || alignment == tomAlignRight.0;
            let wanted = if rtl { tomAlignRight.0 } else { tomAlignLeft.0 };
            let alignment = (automatic && alignment != wanted).then_some(if rtl { PFA_RIGHT } else { PFA_LEFT });
            if mask & tomParaEffectRTL.0 == 0 || (effects & tomParaEffectRTL.0 != 0) != rtl || alignment.is_some() {
                changes.push((at, rtl, alignment));
            }
        }
        if changes.is_empty() {
            return;
        }

        let mut saved = CHARRANGE::default();
        send_ref(self.hwnd, EM_EXGETSEL, 0, &mut saved);
        // CHARRANGE sorts its endpoints. TOM also remembers which end is active.
        // SAFETY: queries on this control's own selection.
        let selection = unsafe { document.GetSelection().ok() };
        let flags = selection.as_ref().and_then(|selection| unsafe { selection.GetFlags().ok() });
        let mut scroll = POINT::default();
        send_ref(self.hwnd, EM_GETSCROLLPOS, 0, &mut scroll);
        let modified = send(self.hwnd, windows::Win32::UI::Controls::EM_GETMODIFY, 0, 0);
        self.quietly(|| {
            for (at, rtl, alignment) in changes {
                self.set_selection(at, 0);
                let mut paragraph = PARAFORMAT2::default();
                paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
                paragraph.Base.dwMask = PFM_RTLPARA;
                paragraph.Base.Anonymous.wEffects = if rtl { PFE_RTLPARA } else { 0 };
                if let Some(alignment) = alignment {
                    paragraph.Base.dwMask |= PFM_ALIGNMENT;
                    paragraph.Base.wAlignment = alignment;
                }
                send_ref(self.hwnd, EM_SETPARAFORMAT, 0, &mut paragraph);
            }
            send_ref(self.hwnd, EM_EXSETSEL, 0, &mut saved);
            if let (Some(selection), Some(flags)) = (&selection, flags) {
                // SAFETY: restore the native active end and other selection flags after its bounds.
                let _ = unsafe { selection.SetFlags(flags) };
            }
            send(self.hwnd, windows::Win32::UI::Controls::EM_SETMODIFY, modified as usize, 0);
            send_ref(self.hwnd, EM_SETSCROLLPOS, 0, &mut scroll);
        });
    }

    /// Changes the selected paragraphs' line spacing in tenths, from single to triple.
    /// Mixed selections use the first paragraph's spacing as their starting point.
    pub fn grow_line_spacing(&self, steps: i32) {
        if steps == 0 {
            return;
        }
        let multiple = (self.format().line_spacing + f64::from(steps) / 10.0).clamp(1.0, 3.0);
        let mut paragraph = PARAFORMAT2::default();
        paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        paragraph.Base.dwMask = PFM_LINESPACING;
        paragraph.bLineSpacingRule = 5;
        paragraph.dyLineSpacing = (multiple * 20.0).round() as i32;
        send_ref(self.hwnd, EM_SETPARAFORMAT, 0, &mut paragraph);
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
        let mut area = RECT { left, top, right: (width - right).max(left + 1), bottom: (height - bottom).max(top + 1) };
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Controls::{EM_GETMODIFY, EM_SETMODIFY};

    #[test]
    fn image_attachment_survives_native_undo_and_rtf_roundtrip() {
        let fixture = TestEdit::new("before after");
        let edit = fixture.0;
        let picture = attachments::Picture::decode(&attachments::test_bitmap()).unwrap();
        edit.set_selection(7, 0);
        edit.insert_picture(&picture);
        let text = edit.text();
        assert_eq!(text, "before \n \nafter");
        let has_picture = |rtf: &[u8]| String::from_utf8_lossy(rtf).contains("\\pict");
        let saved = edit.rtf().unwrap();
        assert!(has_picture(&saved));
        assert!(blankr_core::rtf::has_formatting(&saved, NOTE_FONT_SIZE));
        edit.undo();
        assert_eq!(edit.text(), "before after");
        assert!(!has_picture(&edit.rtf().unwrap()));
        edit.redo();
        assert_eq!(edit.text(), text);
        assert!(has_picture(&edit.rtf().unwrap()));
        let restored = TestEdit::new("");
        assert!(restored.0.set_rtf(&saved));
        assert_eq!(restored.0.text(), text);
        assert!(has_picture(&restored.0.rtf().unwrap()));
    }

    #[test]
    fn selected_images_bypass_plain_checklist_copy() {
        let fixture = TestEdit::new("☐ Task");
        let edit = fixture.0;
        edit.set_checklist_clipboard(true);
        edit.set_selection(edit.len(), 0);
        let picture = attachments::Picture::decode(&attachments::test_bitmap()).unwrap();
        edit.insert_picture(&picture);
        edit.select_all();
        assert!(edit.selection_has_objects());
        assert!(edit.selection_has_attachments());
        assert_eq!(edit.markdown_selection(), None, "native copy must keep the selected picture");
        edit.set_selection(0, 6);
        assert!(!edit.selection_has_objects());
        assert_eq!(edit.markdown_selection().as_deref(), Some("- [ ] Task"));
        edit.set_selection(edit.len(), 0);
        assert!(!edit.selection_has_objects());
    }

    #[test]
    fn visible_text_omits_link_instructions_without_changing_native_positions() {
        let fixture = TestEdit::new("");
        let edit = fixture.0;
        let rtf = br#"{\rtf1\ansi\uc1 Before \u-10179?\u-8704?\par {\field{\*\fldinst HYPERLINK "file:///C:/private/report.pdf"}{\fldrslt Friendly name}}\par \u9744? Task}"#;
        assert!(edit.set_rtf(rtf));
        let native = edit.text();
        assert!(native.contains("HYPERLINK"));
        let visible = "Before 😀\nFriendly name\n☐ Task";
        assert_eq!(edit.visible_text(), visible);
        let label = native.find("Friendly name").unwrap();
        let start = blankr_core::text::utf16_len(&native[..label]);
        edit.set_selection(start, 13);
        let selection = edit.selection();
        assert_eq!(edit.visible_text_range(start, 13), "Friendly name");
        assert_eq!(edit.selection(), selection);
        edit.select_all();
        edit.set_checklist_clipboard(true);
        assert!(edit.selection_has_attachments());
        assert_eq!(edit.markdown_selection(), None, "native copy must keep the hyperlink target");
        assert_eq!(edit.text(), native, "native offset reads keep hidden instructions");
    }

    #[test]
    fn selected_attachment_rtf_survives_cut_and_paste_undo() {
        let source = TestEdit::new("");
        let edit = source.0;
        edit.set_markdown_paste(true);
        edit.set_checklist_clipboard(true);
        edit.insert_plain("☐ Task before image");
        let picture = attachments::Picture::decode(&attachments::test_bitmap()).unwrap();
        edit.insert_picture(&picture);
        edit.insert_note_rtf(br#"{\rtf1\ansi\uc1 {\field{\*\fldinst HYPERLINK "file:///C:/Attachments/report.pdf"}{\fldrslt Report.pdf}}\par End}"#);
        edit.select_all();
        assert!(edit.selection_has_attachments());
        assert_eq!(edit.markdown_selection(), None);
        // This is the native RTF format published by copy/cut. Reading its bytes
        // directly keeps this test independent of the user's system clipboard.
        edit.set_selection(0, edit.len());
        let fragment = edit.stream_out_rtf((SF_RTF | SFF_SELECTION) as usize).unwrap();
        let visible = edit.visible_text();
        assert!(blankr_core::rtf::has_embedded_objects(&fragment));
        assert!(String::from_utf8_lossy(&fragment).contains("HYPERLINK"));
        edit.replace_selection("");
        assert_eq!(edit.visible_text(), "");
        assert!(edit.paste_attachment_rtf(&fragment));
        assert_eq!(edit.visible_text(), visible);
        let restored = edit.rtf().unwrap();
        assert!(blankr_core::rtf::has_embedded_objects(&restored));
        assert!(String::from_utf8_lossy(&restored).contains("file:///C:/Attachments/report.pdf"));
        edit.undo();
        assert_eq!(edit.visible_text(), "");
        edit.undo();
        assert_eq!(edit.visible_text(), visible);

        let source_editor = TestEdit::new("literal");
        source_editor.0.select_all();
        assert!(!source_editor.0.paste_attachment_rtf(&fragment));
        assert_eq!(source_editor.0.text(), "literal");
        edit.set_read_only(true);
        assert!(!edit.paste_attachment_rtf(&fragment));
        edit.set_read_only(false);
        assert!(!edit.paste_attachment_rtf(br"{\rtf1\ansi\b Ordinary formatted text}"));
    }

    #[test]
    fn attachment_rtf_paste_keeps_theme_link_and_intentional_body_colors() {
        use blankr_core::theme::{Appearance, Look, TEXT};
        super::super::use_look(Look { appearance: Appearance::Dark, ..Look::default() });
        let fixture = TestEdit::new("");
        let edit = fixture.0;
        edit.set_markdown_paste(true);
        edit.insert_note_rtf(br#"{\rtf1\ansi{\colortbl ;\red255\green0\blue0;\red0\green0\blue255;}\cf1 Red body\par\cf2 Blue body\cf0\par {\field{\*\fldinst HYPERLINK "file:///C:/Attachments/report.pdf"}{\fldrslt\ul Report.pdf}}\par End}"#);
        edit.set_selection(0, edit.len());
        let fragment = edit.stream_out_rtf((SF_RTF | SFF_SELECTION) as usize).unwrap();
        edit.replace_selection("");
        assert!(edit.paste_attachment_rtf(&fragment));
        let native = edit.text();
        let assert_color = |label: &str, color| {
            let native = edit.text();
            let at = blankr_core::text::utf16_len(&native[..native.find(label).unwrap()]);
            edit.set_selection(at, 1);
            let mut format = char_format(CFM_COLOR);
            send_ref(edit.hwnd, EM_GETCHARFORMAT, SCF_SELECTION as usize, &mut format);
            assert_eq!(format.Base.crTextColor, colorref(color), "{label}");
        };
        assert_color("Report.pdf", TEXT.dark);
        assert_color("Red body", blankr_core::theme::rgb(0xff0000));
        assert_color("Blue body", blankr_core::theme::rgb(0x0000ff));
        assert_color("End", TEXT.dark);
        edit.undo();
        assert_eq!(edit.text(), "");
        edit.redo();
        assert_eq!(edit.text(), native);
        assert_color("Report.pdf", TEXT.dark);
        let saved = blankr_core::rtf::to_automatic_color(&edit.rtf().unwrap(), &[TEXT.light, TEXT.dark]);
        assert!(String::from_utf8_lossy(&saved).contains("file:///C:/Attachments/report.pdf"));
        assert!(edit.set_rtf(&blankr_core::rtf::with_default_color(&saved, TEXT.light)));
        assert_color("Report.pdf", TEXT.light);
        assert_color("Blue body", blankr_core::theme::rgb(0x0000ff));
    }

    #[test]
    fn image_only_notes_and_file_attachment_permissions() {
        let fixture = TestEdit::new("");
        let edit = fixture.0;
        let path = std::env::temp_dir().join(format!("blankr-image-{}.bmp", blankr_core::session::new_id()));
        std::fs::write(&path, attachments::test_bitmap()).unwrap();
        assert!(edit.insert_image_file(&path).is_err(), "source editors stay literal");
        edit.set_markdown_paste(true);
        edit.set_read_only(true);
        assert!(edit.insert_image_file(&path).is_err());
        edit.set_read_only(false);
        edit.insert_image_file(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(edit.text(), " \n");
        assert!(!edit.is_empty());
        assert!(String::from_utf8_lossy(&edit.rtf().unwrap()).contains("\\pict"));
    }

    // A hidden native control: no window activation, clipboard access or message loop.
    struct TestEdit(RichEdit);

    impl TestEdit {
        fn new(text: &str) -> Self {
            // SAFETY: each test initializes COM and owns its hidden control on this thread.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
            load();
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("RICHEDIT50W"),
                    w!(""),
                    WS_POPUP
                        | WS_VSCROLL
                        | WS_HSCROLL
                        | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32),
                    0,
                    0,
                    240,
                    120,
                    None,
                    None,
                    Some(window::instance()),
                    None,
                )
                .unwrap()
            };
            let edit = RichEdit { hwnd };
            send(hwnd, EM_SETUNDOLIMIT, 500, 0);
            let options = send(hwnd, EM_GETLANGOPTIONS, 0, 0) as u32;
            send(hwnd, EM_SETLANGOPTIONS, 0, (options & !IMF_AUTOFONTSIZEADJUST) as isize);
            edit.set_text(text);
            edit.set_base_style(super::super::NOTE_FACE, NOTE_FONT_SIZE, blankr_core::theme::TEXT.light);
            Self(edit)
        }

        fn paragraph(&self, at: usize) -> (bool, PARAFORMAT_ALIGNMENT) {
            self.0.set_selection(at, 0);
            let mut paragraph = PARAFORMAT2::default();
            paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
            send_ref(self.0.hwnd, EM_GETPARAFORMAT, 0, &mut paragraph);
            assert_ne!(paragraph.Base.dwMask.0 & PFM_RTLPARA.0, 0);
            // SAFETY: EM_GETPARAFORMAT populated this member of the union.
            (unsafe { paragraph.Base.Anonymous.wEffects } & 1 != 0, paragraph.Base.wAlignment)
        }
    }

    impl Drop for TestEdit {
        fn drop(&mut self) {
            // SAFETY: the window and COM apartment belong to this thread.
            unsafe {
                DestroyWindow(self.0.hwnd).unwrap();
                CoUninitialize();
            }
        }
    }

    #[test]
    fn task_paste_is_note_only_and_undoable() {
        let fixture = TestEdit::new("before 😀 after");
        let edit = fixture.0;
        let markdown = "- [ ] پنل رصد\r\n- [x] افزودن منابع";
        edit.set_selection(7, 2);
        edit.insert_plain(markdown);
        assert_eq!(edit.text(), "before - [ ] پنل رصد\n- [x] افزودن منابع after");
        edit.undo();
        assert_eq!(edit.text(), "before 😀 after");

        edit.set_checklist_clipboard(true);
        edit.set_selection(7, 2);
        edit.insert_plain(markdown);
        assert_eq!(edit.text(), "before ☐ پنل رصد\n☑ افزودن منابع after");
        let (start, len) = edit.selection();
        assert_eq!(len, 0);
        assert_eq!(start, 7 + blankr_core::text::utf16_len("☐ پنل رصد\n☑ افزودن منابع"));
        edit.undo();
        assert_eq!(edit.text(), "before 😀 after");
        edit.redo();
        assert_eq!(edit.text(), "before ☐ پنل رصد\n☑ افزودن منابع after");

        edit.set_checklist_clipboard(false);
        edit.select_all();
        edit.insert_plain(markdown);
        assert_eq!(edit.text(), markdown.replace("\r\n", "\n"));
    }

    #[test]
    fn task_copy_converts_only_selected_note_checkboxes() {
        let fixture = TestEdit::new("Intro 😀\n☐ پنل رصد\n☑ افزودن منابع\nEnd");
        let edit = fixture.0;
        edit.select_all();
        assert_eq!(edit.markdown_selection(), None);
        edit.set_checklist_clipboard(true);
        assert_eq!(edit.markdown_selection().as_deref(), Some("Intro 😀\n- [ ] پنل رصد\n- [x] افزودن منابع\nEnd"));
        edit.set_selection(blankr_core::text::utf16_len("Intro 😀\n"), blankr_core::text::utf16_len("☐ پنل رصد"));
        assert_eq!(edit.markdown_selection().as_deref(), Some("- [ ] پنل رصد"));
        edit.set_selection(0, 5);
        assert_eq!(edit.markdown_selection(), None);
        edit.set_selection(0, 0);
        assert_eq!(edit.markdown_selection(), None);
    }

    #[test]
    fn markdown_heading_paste_styles_paragraphs_and_roundtrips() {
        let fixture = TestEdit::new("");
        let edit = fixture.0;
        edit.set_checklist_clipboard(true);
        edit.set_markdown_paste(true);
        edit.insert_plain("# عنوان فارسی 😀\r\n\r\nمتن عادی\r\n## English subtitle\r\n- [ ] کار بعدی\r\n");
        let text = "عنوان فارسی 😀\n\nمتن عادی\nEnglish subtitle\n☐ کار بعدی\n";
        assert_eq!(edit.text(), text);
        assert_eq!(edit.selection(), (blankr_core::text::utf16_len(text), 0));
        let second = blankr_core::text::utf16_len("عنوان فارسی 😀\n\nمتن عادی\n");
        let body = blankr_core::text::utf16_len("عنوان فارسی 😀\n\n");
        for (at, size, bold) in [(0, 22.0, true), (body, 11.0, false), (second, 18.0, true)] {
            edit.set_selection(at, 1);
            let format = edit.format();
            assert!((format.size - size).abs() < 0.06, "{format:?}");
            assert_eq!(format.bold, bold);
            let mut paragraph = PARAFORMAT2::default();
            paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
            send_ref(edit.hwnd, EM_GETPARAFORMAT, 0, &mut paragraph);
            let (before, after) = (paragraph.dySpaceBefore, paragraph.dySpaceAfter);
            if bold {
                assert!(before > 0 && after > 0);
            } else {
                assert_eq!((before, after), (0, 0));
            }
        }
        edit.set_auto_direction(0, edit.len());
        assert_eq!(fixture.paragraph(0), (true, PFA_RIGHT));
        assert_eq!(fixture.paragraph(second), (false, PFA_LEFT));
        let formatted = edit.rtf().unwrap();
        assert!(blankr_core::rtf::has_formatting(&formatted, NOTE_FONT_SIZE));
        let restored = TestEdit::new("");
        assert!(restored.0.set_rtf(&formatted));
        assert_eq!(restored.0.text(), text);
        restored.0.set_selection(0, 1);
        assert_eq!(restored.0.format().size, 22.0);
        assert!(restored.0.format().bold);
        edit.undo();
        assert_eq!(edit.text(), "");
        edit.redo();
        assert_eq!(edit.text(), text);
        edit.set_selection(0, 1);
        assert_eq!(edit.format().size, 22.0);
    }

    #[test]
    fn markdown_paste_uses_current_theme_without_a_theme_toggle() {
        use blankr_core::theme::{Appearance, Look, TEXT};

        for appearance in [Appearance::System, Appearance::Light, Appearance::Dark, Appearance::System] {
            super::super::use_look(Look { appearance, ..Look::default() });
            let color = window::themed(TEXT);
            let fixture = TestEdit::new("");
            let edit = fixture.0;
            // A restored rich document can leave the control's default color stale.
            edit.set_base_style(super::super::NOTE_FACE, NOTE_FONT_SIZE, TEXT.light);
            let existing = blankr_core::rtf::with_default_color(b"{\\rtf1\\ansi\\fs22 existing}", color);
            assert!(edit.set_rtf(&existing));
            edit.set_markdown_paste(true);
            edit.select_all();
            edit.insert_plain("# عنوان فارسی\n\nBody text\n## زیرعنوان\n");

            let assert_color = |at: usize| {
                edit.set_selection(at, usize::from(at < edit.len()));
                let mut format = char_format(CFM_COLOR);
                send_ref(edit.hwnd, EM_GETCHARFORMAT, SCF_SELECTION as usize, &mut format);
                assert_eq!(format.Base.dwEffects.0 & CFE_AUTOCOLOR.0, 0, "{appearance:?} at {at}");
                assert_eq!(format.Base.crTextColor, colorref(color), "{appearance:?} at {at}");
            };
            for at in 0..=edit.len() {
                assert_color(at);
            }
            edit.undo();
            assert_eq!(edit.text(), "existing");
            edit.redo();
            assert_color(0);

            edit.select_all();
            edit.insert_plain("## عنوان");
            edit.set_selection(edit.len(), 0);
            assert!(edit.insert_heading_break());
            edit.insert("متن عادی");
            assert_color(edit.len() - 1);

            let saved = blankr_core::rtf::to_automatic_color(&edit.rtf().unwrap(), &[TEXT.light, TEXT.dark]);
            assert!(!blankr_core::rtf::has_custom_color(&saved));
            assert!(edit.set_rtf(&blankr_core::rtf::with_default_color(&saved, color)));
            assert_color(0);
            assert_color(edit.len() - 1);
            edit.set_selection(edit.len(), 0);
            edit.insert_plain("\nادامهٔ متن");
            assert_color(edit.len() - 1);
        }
    }

    #[test]
    fn markdown_paste_keeps_source_and_quick_notes_literal() {
        let fixture = TestEdit::new("");
        let edit = fixture.0;
        let source = "# Title\n\n- [ ] task";
        edit.insert_plain(source);
        assert_eq!(edit.text(), source);
        edit.select_all();
        edit.set_checklist_clipboard(true);
        edit.insert_plain(source);
        assert_eq!(edit.text(), "# Title\n\n☐ task");
        edit.select_all();
        edit.set_markdown_paste(true);
        edit.insert_plain(source);
        assert_eq!(edit.text(), "Title\n\n☐ task");
        edit.select_all();
        edit.set_markdown_paste(false);
        edit.set_checklist_clipboard(false);
        edit.insert_plain(source);
        assert_eq!(edit.text(), source);
    }

    #[test]
    fn markdown_block_paste_preserves_surrounding_text_and_one_undo() {
        let fixture = TestEdit::new("before 😀 after");
        let edit = fixture.0;
        edit.set_markdown_paste(true);
        edit.set_selection(7, 2);
        edit.insert_plain("# عنوان\nbody");
        assert_eq!(edit.text(), "before \nعنوان\nbody\n after");
        for at in [0, edit.len() - 1] {
            edit.set_selection(at, 1);
            assert!(!edit.format().bold);
        }
        edit.undo();
        assert_eq!(edit.text(), "before 😀 after");
        edit.redo();
        assert_eq!(edit.text(), "before \nعنوان\nbody\n after");
        edit.set_selection(8, 1);
        assert!(edit.format().bold);
        assert_eq!(edit.format().size, 22.0);
    }

    #[test]
    fn return_after_markdown_heading_starts_body_text() {
        let fixture = TestEdit::new("");
        let edit = fixture.0;
        edit.set_markdown_paste(true);
        assert!(!edit.insert_heading_break(), "ordinary body text keeps native Return");
        edit.insert_plain("## عنوان");
        edit.undo();
        assert_eq!(edit.text(), "");
        edit.redo();
        assert!(edit.format().bold);
        edit.set_selection(1, 0);
        assert!(!edit.insert_heading_break(), "a split inside a heading keeps native editing");
        edit.set_selection(edit.len(), 0);
        assert!(edit.insert_heading_break());
        assert!(!edit.format().bold);
        assert_eq!(edit.format().size, NOTE_FONT_SIZE);
        assert_eq!(edit.text(), "عنوان\n");
        edit.undo();
        assert_eq!(edit.text(), "عنوان");
        edit.set_selection(0, 1);
        assert!(edit.format().bold);
        edit.redo();
        edit.set_selection(edit.len(), 0);
        edit.insert("متن عادی");
        edit.set_selection(edit.len() - 1, 1);
        assert_eq!(edit.format().size, NOTE_FONT_SIZE);
        assert!(!edit.format().bold);
    }

    #[test]
    fn native_first_strong_direction() {
        let arabic: Vec<u16> = "س".encode_utf16().collect();
        let mut class = 0;
        // Verify that Windows maps Arabic AL to its strong RTL class, just like Hebrew R.
        unsafe { GetStringTypeW(CT_CTYPE2, &arabic, &mut class).unwrap() };
        assert_eq!(u32::from(class), C2_RIGHTTOLEFT);
        for (text, rtl) in [
            ("", false),
            (" 123 ۱۲۳ !?", false),
            ("English فارسی", false),
            ("فارسی English", true),
            ("العربية", true),
            ("עברית", true),
            ("!? ۱۲۳ فارسی", true),
            ("\u{200f}English", true),
            ("\u{200e}فارسی", false),
            ("\u{301}فارسی", true),
            ("😀 فارسی", true),
            ("😀 English", false),
            ("\u{1d400} فارسی", false),   // supplementary L
            ("\u{1e900} English", true),  // Adlam R
            ("\u{1ee00} English", true),  // Arabic mathematical AL
            ("\u{1d7ce} فارسی", true),    // supplementary EN
            ("\u{10d30} English", false), // supplementary AN
        ] {
            assert_eq!(paragraph_is_rtl(&text.encode_utf16().collect::<Vec<_>>()), rtl, "{text:?}");
        }
    }

    #[test]
    fn inclusive_utf16_paragraph_ranges() {
        let units: Vec<u16> = "😀a\rب\u{b}c\r".encode_utf16().collect();
        assert_eq!(direction_paragraphs(&units, 1, 1), [(0, 3)]);
        assert_eq!(direction_paragraphs(&units, 3, 3), [(0, 3), (4, 7)]);
        assert_eq!(direction_paragraphs(&units, 5, 5), [(4, 7)]);
        assert_eq!(direction_paragraphs(&units, 7, 7), [(4, 7), (8, 8)]);
        assert_eq!(direction_paragraphs(&units, usize::MAX, usize::MAX), [(8, 8)]);
        assert_eq!(direction_paragraphs(&[], 0, 0), [(0, 0)]);
    }

    #[test]
    fn native_paragraph_edges_center_and_trailing_blank() {
        let fixture = TestEdit::new("فارسی\nEnglish\nעברית\n");
        let edit = fixture.0;
        edit.set_selection(14, 0);
        edit.set_alignment(super::super::Align::Center);
        let before = edit.raw_utf16();
        edit.set_auto_direction(0, 1);
        assert_eq!(fixture.paragraph(0), (true, PFA_RIGHT));
        assert_eq!(fixture.paragraph(6), (false, PFA_LEFT));
        assert_eq!(fixture.paragraph(14), (false, PFA_CENTER));
        edit.set_auto_direction(0, edit.len());
        assert_eq!(fixture.paragraph(14), (true, PFA_CENTER));
        assert_eq!(fixture.paragraph(edit.len()), (false, PFA_LEFT));
        assert_eq!(edit.raw_utf16(), before);

        // A newline inherits RTL from the original paragraph; normalize its empty successor too.
        edit.set_text("فارسی");
        edit.set_auto_direction(0, edit.len());
        edit.set_selection(edit.len(), 0);
        edit.insert("\n");
        let newline = edit.len() - 1;
        edit.set_auto_direction(newline, newline);
        assert_eq!(fixture.paragraph(0), (true, PFA_RIGHT));
        assert_eq!(fixture.paragraph(edit.len()), (false, PFA_LEFT));

        // A split can move the first strong character into the second paragraph.
        edit.set_text("فارسی");
        edit.set_auto_direction(0, edit.len());
        edit.set_selection(0, 0);
        edit.insert("\n");
        edit.set_auto_direction(0, 0);
        assert_eq!(fixture.paragraph(0), (false, PFA_LEFT));
        assert_eq!(fixture.paragraph(1), (true, PFA_RIGHT));
    }

    #[test]
    fn native_paste_span_soft_break_and_justification() {
        let fixture = TestEdit::new("English\nفارسی\nEnglish");
        let edit = fixture.0;
        edit.set_selection(8, 0);
        edit.insert("עברית\nEnglish\n");
        edit.set_auto_direction(8, 21);
        assert_eq!(fixture.paragraph(0), (false, PFA_LEFT));
        assert_eq!(fixture.paragraph(8), (true, PFA_RIGHT));
        assert_eq!(fixture.paragraph(14), (false, PFA_LEFT));
        assert_eq!(fixture.paragraph(22), (true, PFA_RIGHT));
        assert_eq!(fixture.paragraph(28), (false, PFA_LEFT));

        edit.set_text("English\u{b}فارسی\nفارسی");
        edit.set_auto_direction(8, edit.len());
        assert_eq!(fixture.paragraph(8), (false, PFA_LEFT));
        assert_eq!(fixture.paragraph(edit.len()), (true, PFA_RIGHT));
        let mut paragraph = PARAFORMAT2::default();
        paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        paragraph.Base.dwMask = PFM_ALIGNMENT;
        paragraph.Base.wAlignment = PFA_JUSTIFY;
        send_ref(edit.hwnd, EM_SETPARAFORMAT, 0, &mut paragraph);
        edit.set_auto_direction(edit.len(), edit.len());
        assert_eq!(fixture.paragraph(edit.len()), (true, PFA_JUSTIFY));
    }

    #[test]
    fn native_line_spacing_rules_steps_and_bounds() {
        let fixture = TestEdit::new("English");
        let edit = fixture.0;
        for (rule, spacing, expected) in
            [(0, 0, 1.0), (1, 0, 1.5), (2, 0, 2.0), (3, 240, 1.0), (4, 240, 1.0), (5, 30, 1.5)]
        {
            let mut paragraph = PARAFORMAT2::default();
            paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
            paragraph.Base.dwMask = PFM_LINESPACING;
            paragraph.bLineSpacingRule = rule;
            paragraph.dyLineSpacing = spacing;
            send_ref(edit.hwnd, EM_SETPARAFORMAT, 0, &mut paragraph);
            assert_eq!(edit.format().line_spacing, expected, "rule {rule}");
        }
        edit.grow_line_spacing(1);
        assert_eq!(edit.format().line_spacing, 1.6);
        edit.grow_line_spacing(-1);
        assert_eq!(edit.format().line_spacing, 1.5);
        edit.grow_line_spacing(20);
        assert_eq!(edit.format().line_spacing, 3.0);
        edit.grow_line_spacing(-30);
        assert_eq!(edit.format().line_spacing, 1.0);
        edit.empty_undo();
        edit.grow_line_spacing(0);
        assert_eq!(edit.format().line_spacing, 1.0);
        assert!(!edit.can_undo());
    }

    #[test]
    fn native_line_spacing_mixed_selection() {
        let fixture = TestEdit::new("first\nsecond");
        let edit = fixture.0;
        for (first, second, steps, expected) in [(1.0, 2.0, -1, 1.0), (3.0, 1.0, 1, 3.0)] {
            edit.set_selection(0, 0);
            edit.grow_line_spacing(((first - edit.format().line_spacing) * 10.0_f64).round() as i32);
            edit.set_selection(6, 0);
            edit.grow_line_spacing(((second - edit.format().line_spacing) * 10.0_f64).round() as i32);
            edit.select_all();
            assert!(edit.format().mixed_line_spacing);
            assert_eq!(edit.format().line_spacing, first);
            edit.grow_line_spacing(steps);
            assert!(!edit.format().mixed_line_spacing);
            assert_eq!(edit.format().line_spacing, expected);
            edit.set_selection(6, 0);
            assert_eq!(edit.format().line_spacing, expected);
        }
    }

    #[test]
    fn native_line_spacing_selected_paragraphs_and_undo() {
        let fixture = TestEdit::new("فارسی\nEnglish\nlast");
        let edit = fixture.0;
        edit.select_all();
        let mut paragraph = PARAFORMAT2::default();
        paragraph.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        paragraph.Base.dwMask = PFM_STARTINDENT | PFM_SPACEBEFORE | PFM_SPACEAFTER;
        paragraph.Base.dxStartIndent = 240;
        paragraph.dySpaceBefore = 120;
        paragraph.dySpaceAfter = 160;
        send_ref(edit.hwnd, EM_SETPARAFORMAT, 0, &mut paragraph);
        edit.set_auto_direction(0, edit.len());
        edit.set_selection(6, 0);
        edit.set_alignment(super::super::Align::Center);
        edit.set_selection(1, 7);
        edit.empty_undo();
        let before = edit.rtf().unwrap();
        edit.grow_line_spacing(5);
        assert_eq!(edit.selection(), (1, 7));
        assert!(edit.can_undo());
        let after = edit.rtf().unwrap();
        for (at, rtl, alignment, spacing) in
            [(0, true, PFA_RIGHT, 1.5), (6, false, PFA_CENTER, 1.5), (14, false, PFA_LEFT, 1.0)]
        {
            assert_eq!(fixture.paragraph(at), (rtl, alignment));
            assert_eq!(edit.format().line_spacing, spacing);
            send_ref(edit.hwnd, EM_GETPARAFORMAT, 0, &mut paragraph);
            let (indent, before, after) =
                (paragraph.Base.dxStartIndent, paragraph.dySpaceBefore, paragraph.dySpaceAfter);
            assert_eq!((indent, before, after), (240, 120, 160));
        }
        edit.undo();
        assert_eq!(edit.rtf().unwrap(), before);
        edit.redo();
        assert_eq!(edit.rtf().unwrap(), after);
        assert_eq!(edit.text(), "فارسی\nEnglish\nlast");

        // A caret changes just its containing paragraph.
        edit.set_selection(14, 0);
        edit.grow_line_spacing(1);
        assert_eq!(edit.selection(), (14, 0));
        assert_eq!(edit.format().line_spacing, 1.1);
        edit.set_selection(6, 0);
        assert_eq!(edit.format().line_spacing, 1.5);
    }

    #[test]
    fn native_direction_preserves_selection_viewport_modified_and_undo() {
        let fixture = TestEdit::new(&"English\n".repeat(60));
        let edit = fixture.0;
        edit.set_selection(0, 0);
        edit.insert("فارسی");
        let before = edit.raw_utf16();
        edit.set_selection(2, 16);
        let document = edit.document().unwrap();
        // SAFETY: selection flags on this hidden control's own document.
        let selection = unsafe { document.GetSelection().unwrap() };
        let flags = unsafe { selection.GetFlags().unwrap() } | tomSelStartActive.0;
        unsafe { selection.SetFlags(flags).unwrap() };
        let mut scroll = POINT { x: 0, y: 240 };
        send_ref(edit.hwnd, EM_SETSCROLLPOS, 0, &mut scroll);
        send_ref(edit.hwnd, EM_GETSCROLLPOS, 0, &mut scroll);
        send(edit.hwnd, EM_SETMODIFY, 0, 0);
        edit.set_auto_direction(0, 4);
        assert_eq!(edit.selection(), (2, 16));
        assert_eq!(unsafe { selection.GetFlags().unwrap() }, flags);
        let mut after_scroll = POINT::default();
        send_ref(edit.hwnd, EM_GETSCROLLPOS, 0, &mut after_scroll);
        assert_eq!((after_scroll.x, after_scroll.y), (scroll.x, scroll.y));
        assert_eq!(send(edit.hwnd, EM_GETMODIFY, 0, 0), 0);
        assert_eq!(edit.raw_utf16(), before);
        assert!(edit.can_undo());
        edit.undo();
        assert_eq!(edit.text(), "English\n".repeat(60));
        edit.redo();
        assert_eq!(edit.raw_utf16(), before);
        send(edit.hwnd, EM_SETMODIFY, 1, 0);
        edit.set_read_only(true);
        edit.set_auto_direction(0, edit.len());
        assert!(edit.read_only());
        assert_ne!(send(edit.hwnd, EM_GETMODIFY, 0, 0), 0);
        assert_eq!(fixture.paragraph(0), (true, PFA_RIGHT));

        // An already-correct paragraph must not change selection or format at all.
        let selections = std::rc::Rc::new(std::cell::Cell::new(0));
        let formats = std::rc::Rc::new(std::cell::Cell::new(0));
        let (seen_selections, seen_formats) = (selections.clone(), formats.clone());
        subclass(
            edit.hwnd,
            Box::new(move |_, message, _, _| {
                if message == EM_EXSETSEL {
                    seen_selections.set(seen_selections.get() + 1);
                }
                if message == EM_SETPARAFORMAT {
                    seen_formats.set(seen_formats.get() + 1);
                }
                None
            }),
        );
        edit.set_auto_direction(0, edit.len());
        assert_eq!((selections.get(), formats.get()), (0, 0));
    }
}
