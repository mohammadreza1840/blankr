//! The editor window: it holds the open tabs and keeps every view in step with them.
//!
//! Windows calls back synchronously while it is being updated, so the workspace is only
//! borrowed long enough to read or change it, never across a call that might re-enter.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use blankr_core::attachments::AttachmentStore;
use blankr_core::theme::{Appearance, EDITOR_BG, Look, NOTE_FONT_SIZE, TEXT, code_color};
use blankr_core::workspace::{Platform, Workspace};
use blankr_core::zoom::Zoom;
use blankr_core::{DocumentKind, editing, highlight, rtf, text::flatten_line_breaks, text::line_count};
use blankr_ui::win::richedit::{RichEdit, Span, Style};
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect, MonitorFromWindow,
};
use blankr_ui::win::windows::Win32::System::Ole::RevokeDragDrop;
use blankr_ui::win::windows::Win32::UI::Controls::NMHDR;
use blankr_ui::win::windows::Win32::UI::Controls::RichEdit::{
    EM_GETEVENTMASK, EM_SETEVENTMASK, EN_LINK, EN_SELCHANGE, ENLINK, ENM_LINK,
};
use blankr_ui::win::windows::Win32::UI::HiDpi::GetDpiForSystem;
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::*;
use blankr_ui::win::windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::{
    Align, CODE_FACE, Canvas, Debounce, MenuItem, NOTE_FACE, Prefs, WindowSpec, after, alert, apply_glass,
    choose_files, client_size, create_window as new_window, dark, data_directory, destroy, dpi_scale, focus, focused,
    is_appearance_change, is_glass, keep_active, modifiers, move_window, popup_menu, post, quit_loop, redraw_all, send,
    set_clipboard_text, shell_open, show, surface_message, system_dark, themed, use_look, window_fill, work_area,
};
use blankr_ui::{keys, messages, product, save_look, saved_look};

use super::attachments;
use super::find::{self, Find};
use super::gutter::Gutter;
use super::helper;
use super::overlays::{StatusBar, ZoomBadge};
use super::platform::{Content, WinPlatform};
use super::preview::Preview;
use super::sidepanel::{Model, Selection, SidePanel, Tool};
use super::tabbar::{TabBar, TabInfo};
use super::titlebar::TitleBar;

/// Preference keys, shared with the Mac version.
const LINE_NUMBERS: &str = "showLineNumbers";
const COPY_LINE_BREAKS: &str = "copyPreservesLineBreaks";
const UI_SCALE: &str = "uiScale";
const READING_ZOOM: &str = "readingZoom";
/// Not the name 1.x used, so that updating brings the compact window once.
const WINDOW_FRAME: &str = "editorFrame";

/// The size the window first opens at, and the least it can be, in design units.
const DEFAULT_SIDE: f64 = 600.0;
const MINIMUM: (f64, f64) = (460.0, 420.0);

/// Typing pauses this long before the session is snapshotted, as insurance against crashes.
const AUTOSAVE_DELAY: f64 = 2.0;
const HIGHLIGHT_DELAY: f64 = 0.25;
/// Code is set a little smaller than the Mac's, which Windows draws larger.
const CODE_POINTS: f64 = blankr_core::theme::CODE_FONT_SIZE - 1.0;

pub fn create_window() -> HWND {
    use_look(saved_look(&Prefs::shared()));
    new_window(
        WindowSpec {
            class: "Blankr.Editor",
            title: product().name,
            // No system menu, so Windows draws no buttons of its own over the title bar
            // this program draws. Everything else a window has stays.
            style: WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN,
            ex_style: WINDOW_EX_STYLE::default(),
            frame: RECT { left: 100, top: 100, right: 860, bottom: 860 },
            parent: None,
        },
        Box::new(|hwnd, message, wparam, lparam| {
            if let Some(result) = super::with(|app| app.message(message, wparam, lparam)).flatten() {
                return Some(result);
            }
            if message == WM_DESTROY {
                quit_loop();
            }
            surface_message(hwnd, message, wparam, lparam, &|canvas| {
                canvas.fill(canvas.bounds(), window_fill());
                super::with(|app| app.paint_title(canvas));
            })
        }),
    )
}

fn dropped_files(drop: HDROP) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // SAFETY: reading and then releasing the dropped list.
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        for index in 0..count {
            let length = DragQueryFileW(drop, index, None) as usize;
            let mut buffer = vec![0u16; length + 1];
            DragQueryFileW(drop, index, Some(&mut buffer));
            let path = PathBuf::from(blankr_ui::win::from_wide(&buffer));
            if path.is_file() {
                paths.push(path);
            }
        }
        DragFinish(drop);
    }
    paths
}

/// The changed span in the new text, including a zero-width span for deletions.
fn changed_text_range(previous: &[u16], current: &[u16]) -> Option<(usize, usize)> {
    if previous == current {
        return None;
    }
    let start = previous.iter().zip(current).take_while(|(a, b)| a == b).count();
    let unchanged_end =
        previous[start..].iter().rev().zip(current[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    Some((start, current.len() - unchanged_end))
}

pub struct App {
    prefs: Prefs,
    window: HWND,
    titlebar: TitleBar,
    /// Where the window was before it filled the screen, while it does.
    full_screen: Cell<Option<WINDOWPLACEMENT>>,
    tabbar: TabBar,
    side: SidePanel,
    status: StatusBar,
    badge: ZoomBadge,
    preview: Preview,
    gutter: Gutter,
    text: RichEdit,
    /// The last note text, to recheck direction only in paragraphs touched by an edit.
    direction_text: RefCell<Vec<u16>>,
    find: Find,
    workspace: RefCell<Workspace<WinPlatform>>,
    zoom: Cell<Zoom>,
    line_numbers: Cell<bool>,
    copy_line_breaks: Cell<bool>,
    selection: Cell<Selection>,
    /// The tab whose content the text control is showing; its text is only trusted for
    /// that tab.
    displayed: RefCell<String>,
    renaming: RefCell<Option<String>>,
    line_count: Cell<usize>,
    /// Ctrl+wheel movement not yet worth a zoom step.
    wheel: Cell<i32>,
    highlight: Debounce,
    autosave: Debounce,
    selecting: Debounce,
}

impl App {
    pub fn new(window: HWND) -> App {
        let prefs = Prefs::shared();
        let zoom = Zoom::new(prefs.number(UI_SCALE).unwrap_or(1.0), prefs.number(READING_ZOOM).unwrap_or(1.0));
        let scratch = RichEdit::new(window);
        scratch.detach();
        let workspace = Workspace::open(WinPlatform { scratch }, data_directory());
        let text = RichEdit::new(window);
        let gutter = Gutter::new(window, text);
        let (tabbar, side, status) = (TabBar::new(window), SidePanel::new(window), StatusBar::new(window));
        let (preview, badge) = (Preview::new(window), ZoomBadge::new(window));
        let titlebar = TitleBar::new(window);
        App {
            line_numbers: Cell::new(prefs.bool(LINE_NUMBERS).unwrap_or(false)),
            copy_line_breaks: Cell::new(prefs.bool(COPY_LINE_BREAKS).unwrap_or(true)),
            prefs,
            window,
            titlebar,
            full_screen: Cell::new(None),
            tabbar,
            side,
            status,
            badge,
            preview,
            gutter,
            text,
            direction_text: RefCell::default(),
            find: Find::default(),
            workspace: RefCell::new(workspace),
            zoom: Cell::new(zoom),
            selection: Cell::default(),
            displayed: RefCell::default(),
            renaming: RefCell::default(),
            line_count: Cell::new(0),
            wheel: Cell::new(0),
            highlight: Debounce::default(),
            autosave: Debounce::default(),
            selecting: Debounce::default(),
        }
    }

    /// Fills and shows the window. Called once, after the app is reachable from callbacks.
    pub fn start(&self, files: &[PathBuf]) {
        // Windows measured the frame before this existed to answer; it measures again.
        // SAFETY: refreshing the frame of this program's window.
        unsafe {
            let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.window, None, 0, 0, 0, 0, flags);
        }
        let maximized = self.restore_frame();
        let text = self.text.hwnd;
        // SAFETY: windows of this thread. Handle shell drops ourselves so the editor
        // attaches files in notes and opens source files as tabs.
        unsafe {
            let _ = RevokeDragDrop(text);
            DragAcceptFiles(self.window, true);
            DragAcceptFiles(text, true);
        }
        blankr_ui::win::subclass(
            text,
            Box::new(|_, message, wparam, lparam| {
                super::with(|app| app.text_message(message, wparam, lparam)).flatten()
            }),
        );
        self.show_tab();
        // SAFETY: showing this program's window.
        unsafe {
            let _ = ShowWindow(self.window, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        }
        // Frosted even if another program keeps the keyboard.
        if is_glass() {
            send(self.window, WM_NCACTIVATE, 1, 0);
        }
        self.refocus();
        self.open_files(files);
        helper::sync(&self.prefs);
    }

    pub fn show_window(&self) {
        // SAFETY: bringing this program's window forward.
        unsafe {
            if IsIconic(self.window).as_bool() {
                let _ = ShowWindow(self.window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.window);
        }
        self.refocus();
    }

    /// Puts the window where it was; the first time, a compact square in the middle of
    /// the screen. Returns whether it was maximized.
    fn restore_frame(&self) -> bool {
        let saved = self.prefs.string(WINDOW_FRAME).and_then(|text| {
            let n: Vec<i32> = text.split(',').filter_map(|p| p.parse().ok()).collect();
            let [left, top, right, bottom, maximized] = n[..] else { return None };
            let area = RECT { left, top, right, bottom };
            // SAFETY: a query. A display that has since been unplugged is ignored.
            let visible = unsafe { !MonitorFromRect(&area, MONITOR_DEFAULTTONULL).is_invalid() };
            visible.then_some((area, maximized != 0))
        });
        if let Some((area, maximized)) = saved {
            let placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                showCmd: SW_HIDE.0 as u32,
                rcNormalPosition: area,
                ..Default::default()
            };
            // SAFETY: a placement this program saved earlier.
            unsafe {
                let _ = SetWindowPlacement(self.window, &placement);
            }
            return maximized;
        }
        let screen = work_area(self.window);
        let (across, down) = (screen.right - screen.left, screen.bottom - screen.top);
        let side = (DEFAULT_SIDE * dpi_scale(self.window)).round() as i32;
        let (width, height) = (side.min(across), side.min(down));
        let (x, y) = (screen.left + (across - width) / 2, screen.top + (down - height) / 2);
        move_window(self.window, x, y, width, height);
        false
    }

    fn save_frame(&self) {
        // A window filling the screen is saved as it was before.
        if let Some(placement) = self.full_screen.get().or_else(|| self.placement()) {
            let area = placement.rcNormalPosition;
            // A window closed while minimized comes back as it was before.
            let maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
                || placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 && placement.showCmd == SW_SHOWMINIMIZED.0 as u32;
            let value = format!("{},{},{},{},{}", area.left, area.top, area.right, area.bottom, u8::from(maximized));
            self.prefs.set_string(WINDOW_FRAME, &value);
        }
    }

    fn placement(&self) -> Option<WINDOWPLACEMENT> {
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // SAFETY: a valid out parameter.
        unsafe { GetWindowPlacement(self.window, &mut placement) }.is_ok().then_some(placement)
    }

    /// F11: the window covers its whole screen, without frame or title bar, and back.
    pub fn toggle_full_screen(&self) {
        let framed = (WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0 as isize;
        let flags = SWP_NOOWNERZORDER | SWP_FRAMECHANGED;
        // SAFETY: restyling and placing this program's window.
        unsafe {
            let style = GetWindowLongPtrW(self.window, GWL_STYLE);
            if let Some(before) = self.full_screen.take() {
                SetWindowLongPtrW(self.window, GWL_STYLE, style | framed);
                let _ = SetWindowPlacement(self.window, &before);
                let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
                let _ = SetWindowPos(self.window, None, 0, 0, 0, 0, flags | keep);
            } else {
                let monitor = MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST);
                let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let Some(before) = self.placement() else { return };
                if !GetMonitorInfoW(monitor, &mut screen).as_bool() {
                    return;
                }
                // Known first: changing the style asks about the frame at once.
                self.full_screen.set(Some(before));
                SetWindowLongPtrW(self.window, GWL_STYLE, style & !framed);
                let r = screen.rcMonitor;
                let (width, height) = (r.right - r.left, r.bottom - r.top);
                let _ = SetWindowPos(self.window, Some(HWND_TOP), r.left, r.top, width, height, flags);
            }
        }
        self.layout();
        redraw_all(self.window);
    }

    /// The height of the title bar this window draws, in pixels.
    fn title_height(&self) -> i32 {
        if self.full_screen.get().is_some() { 0 } else { TitleBar::height(dpi_scale(self.window)) }
    }

    fn paint_title(&self, canvas: &Canvas) {
        if self.full_screen.get().is_none() {
            self.titlebar.paint(canvas);
        }
    }

    // Window messages

    fn message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let full_screen = self.full_screen.get().is_some();
        if let Some(result) = self.titlebar.message(message, wparam, lparam, full_screen) {
            return Some(result);
        }
        if let Some(result) = keep_active(self.window, message, lparam) {
            return Some(result);
        }
        if message == find::message() {
            self.find.handle(lparam, self.text);
            return Some(LRESULT(0));
        }
        match message {
            WM_SIZE => {
                self.layout();
                None
            }
            WM_MOVE => {
                self.preview.moved();
                None
            }
            WM_GETMINMAXINFO => {
                let scale = dpi_scale(self.window);
                // SAFETY: Windows passes a MINMAXINFO.
                let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT { x: (MINIMUM.0 * scale) as i32, y: (MINIMUM.1 * scale) as i32 };
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                // SAFETY: Windows passes the suggested rectangle.
                let area = unsafe { *(lparam.0 as *const RECT) };
                move_window(self.window, area.left, area.top, area.right - area.left, area.bottom - area.top);
                after(0.0, || {
                    super::with(App::refresh);
                });
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                let inactive = wparam.0 & 0xFFFF == 0;
                after(0.0, move || {
                    super::with(|app| if inactive { app.snapshot() } else { app.refocus() });
                });
                Some(LRESULT(0))
            }
            WM_SETFOCUS => {
                self.refocus();
                Some(LRESULT(0))
            }
            WM_COMMAND if lparam.0 == self.text.hwnd.0 as isize => {
                match (wparam.0 >> 16) as u32 {
                    EN_CHANGE => self.text_changed(),
                    EN_VSCROLL => self.gutter.redraw(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_NOTIFY => {
                // SAFETY: Windows passes a notification header.
                let header = unsafe { &*(lparam.0 as *const NMHDR) };
                if header.hwndFrom == self.text.hwnd && header.code == EN_SELCHANGE {
                    self.selecting.schedule(0.0, || {
                        super::with(App::update_selection);
                    });
                } else if header.hwndFrom == self.text.hwnd
                    && header.code == EN_LINK
                    && self.kind() == DocumentKind::Note
                {
                    // SAFETY: EN_LINK carries an ENLINK with the clicked field's range.
                    let link = unsafe { &*(lparam.0 as *const ENLINK) };
                    if link.msg == WM_LBUTTONUP && modifiers().control {
                        if let Some(path) = attachments::target_at(
                            self.text,
                            link.chrg.cpMin.max(0) as usize,
                            link.chrg.cpMax.max(0) as usize,
                        ) {
                            self.open_attachment(path);
                        }
                        return Some(LRESULT(1));
                    }
                }
                None
            }
            WM_DROPFILES => {
                self.open_files(&dropped_files(HDROP(wparam.0 as *mut _)));
                Some(LRESULT(0))
            }
            WM_QUERYENDSESSION => {
                self.save_all();
                Some(LRESULT(1))
            }
            WM_CLOSE => {
                self.close();
                Some(LRESULT(0))
            }
            _ if is_appearance_change(message, wparam, lparam) => {
                after(0.0, || {
                    super::with(App::apply_appearance);
                });
                None
            }
            _ => None,
        }
    }

    pub fn close(&self) {
        self.finish_rename();
        self.save_all();
        self.save_frame();
        self.find.close();
        self.preview.hide();
        destroy(self.window);
    }

    fn text_message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match message {
            WM_PASTE if self.kind() == DocumentKind::Note => {
                self.paste();
                Some(LRESULT(0))
            }
            WM_PAINT => {
                // Any repaint may have scrolled.
                self.gutter.scrolled();
                None
            }
            WM_LBUTTONDOWN if self.kind() == DocumentKind::Note => {
                let point = POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) };
                self.text.toggle_checkbox_at(point).then(|| {
                    focus(self.text.hwnd);
                    LRESULT(0)
                })
            }
            WM_CONTEXTMENU => {
                self.context_menu(lparam);
                Some(LRESULT(0))
            }
            WM_DROPFILES => {
                let files = dropped_files(HDROP(wparam.0 as *mut _));
                if self.kind() == DocumentKind::Note {
                    self.attach_files(&files);
                } else {
                    self.open_files(&files);
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    fn context_menu(&self, lparam: LPARAM) {
        let at = if lparam.0 == -1 {
            let mut point = self.text.position(self.text.selection().0);
            // SAFETY: converting a point of this control to the screen.
            unsafe {
                let _ = blankr_ui::win::windows::Win32::Graphics::Gdi::ClientToScreen(self.text.hwnd, &mut point);
            }
            point
        } else {
            blankr_ui::win::cursor_position()
        };
        focus(self.text.hwnd);
        let editable = !self.text.read_only();
        let selected = self.text.selection().1 > 0;
        let attachment = (self.kind() == DocumentKind::Note)
            .then(|| {
                let mut point = at;
                // The menu point is on screen; link lookup uses editor coordinates.
                // SAFETY: converting a point for this control.
                unsafe {
                    let _ = blankr_ui::win::windows::Win32::Graphics::Gdi::ScreenToClient(self.text.hwnd, &mut point);
                }
                attachments::target_near(self.text, point)
            })
            .flatten();
        let item = |id, title, enabled| MenuItem::Command { id, title, checked: false, enabled };
        let chosen = popup_menu(
            self.window,
            at,
            &[
                item(1, "Undo\tCtrl+Z", editable && self.text.can_undo()),
                MenuItem::Separator,
                item(2, "Cut\tCtrl+X", editable && selected),
                item(3, "Copy\tCtrl+C", selected),
                item(4, "Paste\tCtrl+V", editable),
                MenuItem::Separator,
                item(5, "Select All\tCtrl+A", true),
                MenuItem::Separator,
                item(6, "Attach image or file…\tCtrl+Shift+A", editable && self.kind() == DocumentKind::Note),
                item(7, "Open attachment\tCtrl+click", attachment.is_some()),
            ],
        );
        match chosen {
            Some(1) => self.text.undo(),
            Some(2) => self.text.cut(),
            Some(3) => {
                if !self.copy() {
                    self.text.copy();
                }
            }
            Some(4) => self.paste(),
            Some(5) => self.text.select_all(),
            Some(6) => self.present_attach_panel(),
            Some(7) => {
                if let Some(path) = attachment {
                    self.open_attachment(path);
                }
            }
            _ => {}
        }
    }

    // Keyboard

    /// Sees each message before it is delivered; true means it has been dealt with.
    pub fn accelerator(&self, message: &MSG) -> bool {
        let ours = message.hwnd == self.window
            // SAFETY: a query.
            || unsafe { IsChild(self.window, message.hwnd).as_bool() };
        if !ours {
            return false;
        }
        if message.message == WM_MOUSEWHEEL {
            if !modifiers().control {
                return false;
            }
            let turned = self.wheel.get() + i32::from((message.wParam.0 >> 16) as i16);
            // Touchpads report many small movements; a mouse wheel one notch of 120.
            let steps = turned / 120;
            self.wheel.set(turned % 120);
            for _ in 0..steps.abs() {
                self.zoom_step(steps > 0);
            }
            return true;
        }
        if message.message != WM_KEYDOWN {
            return false;
        }
        let key = message.wParam.0 as u32;
        let held = modifiers();
        let in_text = message.hwnd == self.text.hwnd;
        if key == u32::from(VK_F11.0) {
            // Holding the key down switches once.
            if message.lParam.0 & (1 << 30) == 0 {
                self.toggle_full_screen();
            }
            return true;
        }
        if key == u32::from(VK_F3.0) {
            self.find.again(self.window, self.text, !held.shift);
            return true;
        }
        if key == u32::from(VK_RETURN.0) && in_text && !held.control && !held.alt && !held.shift {
            return self.insert_newline();
        }
        if in_text && key == u32::from(VK_INSERT.0) && held.shift && !held.control && !held.alt {
            self.paste();
            return true;
        }
        // Ctrl+Alt is AltGr on many keyboards, which types characters.
        if !held.control || held.alt {
            return false;
        }
        if in_text {
            let note = !self.kind().is_viewer();
            match u8::try_from(key).unwrap_or(0) {
                b'V' => {
                    self.paste();
                    return true;
                }
                // In code these do nothing; left to the control they would style it.
                letter @ (b'B' | b'I' | b'U') => {
                    if note {
                        self.format(match letter {
                            b'B' => Tool::Bold,
                            b'I' => Tool::Italic,
                            _ => Tool::Underline,
                        });
                    }
                    return true;
                }
                b'Z' if held.shift => {
                    self.text.redo();
                    return true;
                }
                b'C' => return self.copy(),
                _ if key == u32::from(VK_INSERT.0) => return self.copy(),
                _ => {}
            }
        }
        self.shortcut(key, held.shift)
    }

    /// A Ctrl shortcut that works wherever the keyboard is.
    pub fn shortcut(&self, key: u32, shift: bool) -> bool {
        match VIRTUAL_KEY(key as u16) {
            VK_A if shift && self.kind() == DocumentKind::Note => self.present_attach_panel(),
            VK_T => self.new_tab(),
            VK_O => self.present_open_panel(),
            VK_W => self.close(),
            VK_F if !self.preview.is_visible() => self.find.open(self.window, self.text, false),
            VK_H if !self.preview.is_visible() => self.find.open(self.window, self.text, true),
            VK_G => self.find.again(self.window, self.text, !shift),
            VK_E => self.find.use_selection(self.text),
            VK_L if shift => self.toggle_line_numbers(),
            VK_OEM_PLUS | VK_ADD => self.zoom_step(true),
            VK_OEM_MINUS | VK_SUBTRACT => self.zoom_step(false),
            VK_0 | VK_NUMPAD0 => self.zoom_reset(),
            _ => return false,
        }
        true
    }

    /// Copies the selection if it needs special handling; false leaves it to the control.
    fn copy(&self) -> bool {
        let (start, length) = self.text.selection();
        let viewer = self.kind().is_viewer();
        if length == 0 || (!viewer && self.copy_line_breaks.get()) {
            return false;
        }
        if !viewer && self.text.selection_has_attachments() {
            // Native copying retains selected images and rich attachment data.
            return false;
        }
        // Code is copied as exact plain text, line breaks and all.
        let mut text = self.text.visible_text_range(start, length);
        if !viewer {
            text = flatten_line_breaks(&editing::checklist_to_markdown(&text));
        }
        set_clipboard_text(self.window, &text.replace('\n', "\r\n"));
        true
    }

    // State

    fn kind(&self) -> DocumentKind {
        self.workspace.borrow().active().kind
    }

    /// The app's own zoom (Windows scales for the display itself).
    fn scale(&self) -> f64 {
        self.zoom.get().app_scale(1.0)
    }

    /// The editor text carries its own reading zoom in every document mode.
    fn reading_scale(&self) -> f64 {
        self.scale() * self.zoom.get().reading
    }

    fn text_scale(&self) -> f64 {
        self.reading_scale()
    }

    /// Pixels per design unit for everything around the text.
    fn pixels(&self) -> f64 {
        self.scale() * dpi_scale(self.window)
    }

    // Layout and chrome

    fn layout(&self) {
        let (width, height) = client_size(self.window);
        if width == 0 || height == 0 {
            return;
        }
        let scale = self.pixels();
        let viewer = self.kind().is_viewer();
        let whole = |v: f64| v.round() as i32;
        let title = self.title_height();
        self.titlebar.layout(dpi_scale(self.window), title > 0);
        let top = title + whole(TabBar::height(scale));
        let side = whole(SidePanel::width(scale));
        let bottom = if viewer { whole(StatusBar::height(scale)) } else { 0 };
        let main = (width - side).max(0);
        let body = (height - top - bottom).max(0);
        move_window(self.tabbar.view.hwnd, 0, title, width, top - title);
        self.tabbar.layout();
        move_window(self.side.view.hwnd, main, top, side, (height - top).max(0));
        self.side.layout();

        let preview = self.preview.is_visible();
        let numbers = self.line_numbers.get() && !preview;
        let text_pixels = self.text_scale() * dpi_scale(self.window);
        let gutter = if numbers { self.gutter.width(text_pixels) } else { 0 };
        show(self.gutter.view.hwnd, numbers);
        show(self.text.hwnd, !preview);
        move_window(self.gutter.view.hwnd, 0, top, gutter, body);
        move_window(self.text.hwnd, gutter, top, (main - gutter).max(0), body);
        // Notes get roomy margins; with the gutter showing, less on the side.
        let (side_margin, top_margin) = match (viewer, numbers) {
            (true, _) => (12.0, 14.0),
            (false, true) => (20.0, 40.0),
            (false, false) => (48.0, 40.0),
        };
        self.text.set_zoom(self.text_scale() * dpi_scale(self.window) / system_scale());
        let (x, y) = (whole(side_margin * text_pixels), whole(top_margin * text_pixels));
        self.text.set_padding(x, y, x, 0);
        move_window(self.preview.view.hwnd, 0, top, main, body);
        show(self.status.view.hwnd, viewer);
        move_window(self.status.view.hwnd, 0, top + body, main, bottom);
        apply_glass(self.window);
        self.gutter.redraw();
    }

    fn refresh_tabs(&self) {
        // Rebuilding the tabs would throw away the field being typed into.
        if self.renaming.borrow().is_some() {
            return;
        }
        let tabs = {
            let workspace = self.workspace.borrow();
            workspace
                .tabs()
                .iter()
                .map(|t| TabInfo {
                    id: t.id.clone(),
                    title: t.title(),
                    custom_title: t.custom_title.clone(),
                    path: t.file.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    selected: t.id == workspace.selected_id(),
                })
                .collect()
        };
        self.tabbar.show(tabs, self.pixels());
    }

    fn refresh_side(&self) {
        let model = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            Model {
                kind: tab.kind,
                editing: tab.editing,
                wraps: tab.wraps,
                selection: self.selection.get(),
                line_numbers: self.line_numbers.get(),
                copy_line_breaks: self.copy_line_breaks.get(),
                reading: self.zoom.get().reading,
                scale: self.pixels(),
            }
        };
        self.side.show(model);
    }

    fn refresh_status(&self) {
        let (kind, editing, path) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.kind, tab.editing, tab.file.as_ref().map(|p| p.to_string_lossy().into_owned()))
        };
        if !kind.is_viewer() {
            return;
        }
        let mode = match (kind, editing) {
            (DocumentKind::Markdown, true) => "Editing source",
            (DocumentKind::Markdown, false) => "Preview",
            (_, true) => "Editing",
            (_, false) => "Read-only",
        };
        let lines = self.line_count.get();
        let plural = if lines == 1 { "" } else { "s" };
        let left = format!("{}  \u{00B7}  {} line{plural}", kind.display_name(), grouped(lines));
        self.status.show(&left, mode, path.as_deref(), self.pixels());
    }

    /// Redraws everything around the text and applies the zoom.
    fn refresh(&self) {
        self.refresh_tabs();
        self.refresh_side();
        self.refresh_status();
        self.layout();
        self.preview.set_zoom(self.reading_scale());
    }

    // Text

    /// Takes the live text back from the text control.
    fn flush(&self) {
        let id = self.displayed.borrow().clone();
        // Nothing can have changed in read-only text.
        if id.is_empty() || self.text.read_only() {
            return;
        }
        let (viewer, crlf) = {
            let workspace = self.workspace.borrow();
            (workspace.active().kind.is_viewer(), workspace.active().content.crlf)
        };
        let content = if viewer {
            Content { text: self.text.text().into(), rtf: None, formatted: false, crlf }
        } else {
            Content::from_control(&self.text, crlf)
        };
        self.workspace.borrow_mut().set_active_content(&id, content);
    }

    fn configure_text(&self) {
        let (kind, editable, wraps) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.kind, tab.editable(), tab.wraps)
        };
        self.text.set_read_only(!editable);
        self.text.set_checklist_clipboard(kind == DocumentKind::Note);
        self.text.set_markdown_paste(kind == DocumentKind::Note);
        let events = send(self.text.hwnd, EM_GETEVENTMASK, 0, 0) as u32;
        send(self.text.hwnd, EM_SETEVENTMASK, 0, (events | ENM_LINK) as isize);
        self.text.set_spellcheck(!kind.is_viewer());
        self.text.set_wrapping(!kind.is_viewer() || wraps);
    }

    /// Puts a tab's content into the text control in the current theme.
    fn load_text(&self, kind: DocumentKind, content: &Content) {
        self.text.set_background(themed(EDITOR_BG));
        if !kind.is_viewer()
            && let Some(data) = &content.rtf
            && self.text.set_rtf(&rtf::with_default_color(data, themed(TEXT)))
        {
            return;
        }
        let (face, points) = if kind.is_viewer() { (CODE_FACE, CODE_POINTS) } else { (NOTE_FACE, NOTE_FONT_SIZE) };
        self.text.set_text("");
        self.text.set_base_style(face, points, themed(TEXT));
        self.text.set_text(&content.text);
        self.text.set_base_style(face, points, themed(TEXT));
    }

    /// Loads the selected tab into the text control.
    fn show_tab(&self) {
        let (id, kind, content) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.id.clone(), tab.kind, tab.content.clone())
        };
        self.highlight.cancel();
        // Until the new text is in place, the control belongs to no tab.
        self.displayed.borrow_mut().clear();
        self.line_count.set(line_count(&content.text));
        self.update_preview();
        self.load_text(kind, &content);
        self.configure_text();
        if !kind.is_viewer() {
            let units = self.text.utf16();
            self.text.set_auto_direction(0, units.len());
            *self.direction_text.borrow_mut() = units;
        } else {
            self.direction_text.borrow_mut().clear();
        }
        self.text.set_selection(0, 0);
        // Undo history belongs to the text that was just swapped out.
        self.text.empty_undo();
        *self.displayed.borrow_mut() = id;
        self.gutter.text_changed();
        self.refresh();
        self.tabbar.reveal_selected();
        if kind.is_viewer() {
            self.schedule_highlight(0.0);
        }
        self.update_selection();
        after(0.0, || {
            super::with(|app| {
                // Each tab opens at its top, even if layout was still settling.
                app.text.scroll_to_start();
                app.refocus();
            });
        });
    }

    /// Colors code after a short pause. A newer request, or a tab switch, replaces it.
    fn schedule_highlight(&self, delay: f64) {
        self.highlight.schedule(delay, || {
            super::with(App::highlight_now);
        });
    }

    fn highlight_now(&self) {
        let Some(language) = self.kind().source_language() else { return };
        let text = self.text.text();
        self.line_count.set(line_count(&text));
        let spans: Vec<Span> = highlight::highlight(&text, language)
            .unwrap_or_default()
            .iter()
            .map(|token| {
                use highlight::Role;
                Span {
                    start: token.start,
                    len: token.len,
                    color: themed(code_color(token.role).unwrap_or(TEXT)),
                    bold: matches!(token.role, Role::Heading | Role::Strong),
                    italic: matches!(token.role, Role::Emphasis | Role::Comment),
                }
            })
            .collect();
        self.text.highlight(themed(TEXT), &spans);
        self.refresh_status();
    }

    fn update_preview(&self) {
        let shown = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            tab.shows_preview().then(|| {
                (
                    tab.id.clone(),
                    workspace.platform.plain_text(&tab.content),
                    tab.file.as_ref().and_then(|f| f.parent()).map(PathBuf::from),
                )
            })
        };
        match shown {
            Some((id, source, folder)) => {
                self.preview.show(&id, &source, folder.as_deref(), self.reading_scale());
            }
            None => self.preview.hide(),
        }
    }

    pub fn refocus(&self) {
        // A find box keeps the keyboard until the editor window is clicked.
        if self.renaming.borrow().is_some() {
            return;
        }
        if self.preview.is_visible() {
            self.preview.focus();
        } else if focused() != self.text.hwnd {
            focus(self.text.hwnd);
        }
    }

    fn text_changed(&self) {
        if self.displayed.borrow().is_empty() {
            return;
        }
        let (first, viewer) = {
            let mut workspace = self.workspace.borrow_mut();
            let first = workspace.mark_edited();
            (first, workspace.active().kind.is_viewer())
        };
        if !viewer {
            let units = self.text.utf16();
            let changed = changed_text_range(&self.direction_text.borrow(), &units);
            *self.direction_text.borrow_mut() = units;
            if let Some((start, end)) = changed {
                self.text.set_auto_direction(start, end);
            }
        }
        self.gutter.text_changed();
        if self.line_numbers.get() {
            // The gutter widens as the line count gains digits.
            let width = self.gutter.width(self.text_scale() * dpi_scale(self.window));
            if width == client_size(self.gutter.view.hwnd).0 {
                self.gutter.redraw();
            } else {
                self.layout();
            }
        }
        if viewer {
            self.schedule_highlight(HIGHLIGHT_DELAY);
        }
        if first {
            self.refresh_tabs();
        }
        self.autosave.schedule(AUTOSAVE_DELAY, || {
            super::with(App::snapshot);
        });
    }

    fn update_selection(&self) {
        if self.kind().is_viewer() {
            return;
        }
        let (start, _) = self.text.selection();
        let (_, line) = self.text.line_at(start);
        let state = Selection {
            format: self.text.format(),
            checklist: editing::is_checklist_line(&line),
            numbered: editing::numbered_prefix(&line).is_some(),
        };
        if state != self.selection.get() {
            self.selection.set(state);
            self.refresh_side();
        }
    }

    /// Return in code keeps the indentation; in notes it continues lists. Returns true
    /// when handled here.
    fn insert_newline(&self) -> bool {
        if self.text.read_only() {
            return false;
        }
        if self.kind() == DocumentKind::Note && self.text.insert_heading_break() {
            return true;
        }
        let (start, length) = self.text.selection();
        let (line_start, line) = self.text.line_at(start);
        let edit = if self.kind().is_viewer() {
            let before = self.text.text_range(line_start, start.saturating_sub(line_start));
            Some(editing::code_newline(&before, start, length))
        } else if !self.text.is_empty() {
            editing::note_newline(&line, line_start, start, length)
        } else {
            None
        };
        let Some(edit) = edit else { return false };
        self.text.apply(&edit);
        self.text.scroll_to_caret();
        true
    }

    // Tabs

    pub fn new_tab(&self) {
        self.finish_rename();
        self.flush();
        self.workspace.borrow_mut().add_tab();
        self.show_tab();
    }

    pub fn tab_clicked(&self, id: &str, rename: bool) {
        if rename {
            if self.renaming.borrow().as_deref() == Some(id) {
                return;
            }
            self.finish_rename();
            self.select_tab(id);
            *self.renaming.borrow_mut() = Some(id.to_owned());
            self.tabbar.begin_rename(id);
        } else {
            self.select_tab(id);
            self.refocus();
        }
    }

    fn select_tab(&self, id: &str) {
        self.finish_rename();
        if self.workspace.borrow().selected_id() == id {
            return;
        }
        self.flush();
        if self.workspace.borrow_mut().select(id) {
            self.show_tab();
        }
    }

    pub fn rename_changed(&self, id: &str) {
        if self.renaming.borrow().as_deref() != Some(id) {
            return;
        }
        if let Some(draft) = self.tabbar.draft(id) {
            self.workspace.borrow_mut().set_title_draft(id, &draft);
        }
    }

    pub fn finish_rename(&self) {
        let Some(id) = self.renaming.borrow_mut().take() else { return };
        self.workspace.borrow_mut().commit_title(&id);
        self.tabbar.end_rename();
        self.refresh_tabs();
        // Not when the whole program lost the keyboard.
        // SAFETY: a query.
        if unsafe { GetForegroundWindow() } == self.window {
            self.refocus();
        }
    }

    pub fn close_tab(&self, id: &str) {
        self.finish_rename();
        self.flush();
        let before = self.workspace.borrow().selected_id().to_owned();
        let result = self.workspace.borrow_mut().close(id);
        if let Err(error) = result {
            self.alert(
                &format!("{} couldn't save \u{201C}{}\u{201D}.", product().name, error.title),
                "The tab was left open so nothing is lost.",
            );
            return;
        }
        let changed = self.workspace.borrow().selected_id() != before;
        if changed {
            self.show_tab();
        } else {
            self.refresh_tabs();
            self.refocus();
        }
    }

    pub fn open_files(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.finish_rename();
        self.flush();
        let failed = self.workspace.borrow_mut().open_files(paths);
        if failed.len() < paths.len() {
            self.show_tab();
        }
        for path in failed {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let app = product().name;
            self.alert(
                &format!("{app} couldn't open \u{201C}{name}\u{201D}."),
                &format!(
                    "{app} shows notes, Markdown and code. This file isn't text it can read (it may be an image, \
                     archive or other binary file)."
                ),
            );
        }
    }

    fn present_open_panel(&self) {
        let paths = choose_files(self.window, "Open notes, Markdown or code", &[("All files", "*.*")]);
        self.open_files(&paths);
    }

    fn present_attach_panel(&self) {
        if self.kind() != DocumentKind::Note || self.text.read_only() {
            return;
        }
        let paths = choose_files(self.window, "Attach images or files", &[("All files", "*.*")]);
        self.attach_files(&paths);
        self.refocus();
    }

    fn attach_files(&self, paths: &[PathBuf]) {
        if self.kind() != DocumentKind::Note || self.text.read_only() {
            return;
        }
        let store = AttachmentStore::new(data_directory());
        for path in paths {
            // Decodable images embed in the note; other files keep a managed copy.
            if self.text.insert_image_file(path).is_ok() {
                continue;
            }
            match store.import(path) {
                Ok(attachment) => attachments::insert_file(self.text, &attachment),
                Err(error) => self.alert("The file couldn't be attached.", &format!("{}: {error}", path.display())),
            }
        }
        if !paths.is_empty() {
            self.text_changed();
            self.update_selection();
        }
    }

    fn paste(&self) {
        if self.kind() == DocumentKind::Note && !self.text.read_only() {
            let paths = attachments::clipboard_files(self.window);
            if !paths.is_empty() {
                self.attach_files(&paths);
                return;
            }
        }
        self.text.paste_plain();
    }

    fn open_attachment(&self, path: PathBuf) {
        if path.is_file() {
            shell_open(&path.to_string_lossy());
        } else {
            self.alert("The attachment couldn't be opened.", "Its saved copy is no longer available.");
        }
    }

    fn alert(&self, message: &str, detail: &str) {
        let (message, detail) = (message.to_owned(), detail.to_owned());
        // Deferred so it also works for files opened before the window is on screen.
        after(0.0, move || {
            super::with(|app| alert(Some(app.window), &message, &detail));
        });
    }

    // Saving

    /// Saves every tab to disk and records the open tabs for the next launch.
    fn save_all(&self) {
        self.autosave.cancel();
        self.flush();
        if let Err(error) = self.workspace.borrow_mut().save_all_for_termination() {
            eprintln!("{} could not record the session: {error}", product().name);
        }
    }

    /// Crash insurance that never touches the user's files.
    fn snapshot(&self) {
        self.autosave.cancel();
        self.flush();
        if let Err(error) = self.workspace.borrow().save_session() {
            eprintln!("{} could not record the session: {error}", product().name);
        }
    }

    // Commands

    /// A note tool. Always true, so it can answer a shortcut.
    fn format(&self, tool: Tool) -> bool {
        if self.text.read_only() {
            return true;
        }
        let (start, length) = self.text.selection();
        let styled = |style| {
            self.text.toggle(style);
            length > 0
        };
        let changed = match tool {
            Tool::Bold => styled(Style::Bold),
            Tool::Italic => styled(Style::Italic),
            Tool::Underline => styled(Style::Underline),
            Tool::Larger | Tool::Smaller => {
                self.text.grow_font(if tool == Tool::Larger { 1 } else { -1 });
                length > 0
            }
            Tool::MoreSpacing | Tool::LessSpacing => {
                self.text.grow_line_spacing(if tool == Tool::MoreSpacing { 1 } else { -1 });
                !self.text.is_empty()
            }
            Tool::AlignLeft | Tool::AlignCenter | Tool::AlignRight => {
                self.text.set_alignment(match tool {
                    Tool::AlignCenter => Align::Center,
                    Tool::AlignRight => Align::Right,
                    _ => Align::Left,
                });
                !self.text.is_empty()
            }
            Tool::Checklist => {
                let previous = (start > 0).then(|| self.text.text_range(start - 1, 1).chars().next()).flatten();
                self.text.apply(&editing::insert_checklist(previous, start, length));
                true
            }
            Tool::NumberedList => {
                let (line_start, line) = self.text.line_at(start);
                let previous = (line_start > 0).then(|| self.text.line_at(line_start - 1).1);
                self.text.apply(&editing::toggle_numbered(&line, line_start, previous.as_deref(), start));
                true
            }
            _ => false,
        };
        // Changes of appearance aren't always reported by the control.
        if changed {
            self.text_changed();
        }
        self.update_selection();
        self.refocus();
        true
    }

    pub fn run(&self, tool: Tool) {
        match tool {
            Tool::Attach => self.present_attach_panel(),
            Tool::LineNumbers => self.toggle_line_numbers(),
            Tool::CopyLineBreaks => self.toggle_copy_line_breaks(),
            Tool::Preview => self.set_editing(false),
            Tool::Source => self.set_editing(true),
            Tool::ToggleEditing => {
                let editing = self.workspace.borrow().active().editing;
                self.set_editing(!editing);
            }
            Tool::ZoomIn => self.zoom_step(true),
            Tool::ZoomOut => self.zoom_step(false),
            Tool::ResetReading => self.zoom_reset(),
            Tool::Wrap => {
                let wraps = self.workspace.borrow().active().wraps;
                if self.workspace.borrow_mut().set_wraps(!wraps) {
                    self.apply_mode();
                }
            }
            Tool::Panel => helper::show_panel(&self.prefs),
            Tool::Appearance => self.appearance_menu(),
            Tool::Info => self.info_menu(),
            note_tool => {
                self.format(note_tool);
                return;
            }
        }
        if tool != Tool::Panel {
            // The keyboard goes back to the text, not the button just clicked.
            self.refocus();
        }
    }

    /// The three themes, with the chosen one ticked.
    fn appearance_menu(&self) {
        let current = saved_look(&self.prefs).appearance;
        let items: Vec<MenuItem> = (1..)
            .zip(Appearance::ALL)
            .map(|(id, choice)| MenuItem::Command {
                id,
                title: choice.title(),
                checked: choice == current,
                enabled: true,
            })
            .collect();
        let chosen = popup_menu(self.window, self.side.menu_position(Tool::Appearance), &items);
        if let Some((_, choice)) = (1..).zip(Appearance::ALL).find(|(id, _)| chosen == Some(*id)) {
            self.choose_appearance(choice);
        }
    }

    /// Windows has no menu bar here, so the info button also holds the menu's commands.
    fn info_menu(&self) {
        let background = self.prefs.bool(keys::RUN_IN_BACKGROUND).unwrap_or(false);
        let about = |id, title| MenuItem::Command { id, title, checked: false, enabled: false };
        let full_screen = self.full_screen.get().is_some();
        let chosen = popup_menu(
            self.window,
            self.side.menu_position(Tool::Info),
            &[
                MenuItem::new(1, "New Tab\tCtrl+T"),
                MenuItem::new(2, "Open\u{2026}\tCtrl+O"),
                MenuItem::Command { id: 5, title: "Full Screen\tF11", checked: full_screen, enabled: true },
                MenuItem::Separator,
                MenuItem::new(3, "Quick Notes && Clipboard"),
                MenuItem::Command { id: 4, title: "Run in System Tray", checked: background, enabled: true },
                MenuItem::Separator,
                about(10, product().name),
                about(11, "Sabiq Sabry"),
                about(12, "novusian"),
                about(13, "\u{00A9} 2026 novusian. All rights reserved."),
            ],
        );
        match chosen {
            Some(1) => self.new_tab(),
            Some(2) => self.present_open_panel(),
            Some(3) => helper::show_panel(&self.prefs),
            Some(4) => helper::set_enabled(&self.prefs, !background),
            Some(5) => self.toggle_full_screen(),
            _ => {}
        }
    }

    /// Re-applies the tab's mode without reloading its text, keeping selection and undo.
    fn apply_mode(&self) {
        self.update_preview();
        self.configure_text();
        self.refresh();
    }

    fn set_editing(&self, editing: bool) {
        self.flush();
        if !self.workspace.borrow_mut().set_editing(editing) {
            return;
        }
        self.apply_mode();
    }

    fn toggle_line_numbers(&self) {
        let on = !self.line_numbers.get();
        self.line_numbers.set(on);
        self.prefs.set_bool(LINE_NUMBERS, on);
        self.apply_mode();
    }

    fn toggle_copy_line_breaks(&self) {
        let on = !self.copy_line_breaks.get();
        self.copy_line_breaks.set(on);
        self.prefs.set_bool(COPY_LINE_BREAKS, on);
        self.refresh_side();
    }

    // Find and replace

    #[cfg(feature = "test-hooks")]
    pub fn open_replace(&self) {
        self.find.open(self.window, self.text, true);
    }

    // Appearance

    pub fn choose_appearance(&self, appearance: Appearance) {
        self.change_look(Look { appearance, ..saved_look(&self.prefs) });
    }

    /// The glass is set in the panel; test builds can also set it here.
    #[cfg(feature = "test-hooks")]
    pub fn choose_transparency(&self, percent: u8) {
        self.change_look(Look { transparency: percent.min(100), ..saved_look(&self.prefs) });
    }

    /// Saves a choice and shows it at once, here and in the panel.
    fn change_look(&self, look: Look) {
        save_look(&self.prefs, look);
        self.show_look(look);
        post("panel", messages::LOOK_FROM_EDITOR, &look.message());
    }

    /// The panel changed the theme or the glass.
    pub fn look_received(&self, message: &str) {
        let look = Look::parse(message).unwrap_or_else(|| saved_look(&self.prefs));
        self.show_look(look);
    }

    /// Follows the system's light or dark choice and its transparency setting.
    fn apply_appearance(&self) {
        self.show_look(saved_look(&self.prefs));
    }

    fn show_look(&self, look: Look) {
        if look.appearance.is_dark(system_dark()) != dark() {
            // Taken back before the colors change under it.
            self.flush();
        }
        let switched = use_look(look);
        // First the glass is put in place, which the views below ask about.
        self.layout();
        if switched {
            self.recolor();
        }
        self.preview.theme_changed();
        redraw_all(self.window);
    }

    /// Puts the colors of the other theme on everything.
    fn recolor(&self) {
        let (kind, content) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.kind, tab.content.clone())
        };
        let custom = content.rtf.as_deref().is_some_and(rtf::has_custom_color);
        if !kind.is_viewer() && custom {
            // Recoloring everything would lose the note's own colors, so it is reloaded.
            self.show_tab();
        } else {
            self.text.set_colors(themed(TEXT), themed(EDITOR_BG));
            if kind.is_viewer() {
                self.schedule_highlight(0.0);
            }
        }
        self.tabbar.theme_changed();
        self.side.theme_changed();
        self.refresh();
    }

    // Zoom

    /// Applies a zoom change, remembers it and shows the new level.
    fn change_zoom(&self, change: impl FnOnce(&mut Zoom)) {
        let before = self.zoom.get();
        let mut zoom = before;
        change(&mut zoom);
        if zoom == before {
            return;
        }
        self.zoom.set(zoom);
        self.prefs.set_number(UI_SCALE, zoom.ui_scale);
        self.prefs.set_number(READING_ZOOM, zoom.reading);
        self.refresh();
        let value = if zoom.reading != before.reading { zoom.reading } else { zoom.ui_scale };
        let scale = self.pixels();
        let width = client_size(self.window).0;
        self.badge.flash(Zoom::percent(value), scale, width, self.title_height() + (48.0 * scale) as i32);
    }

    pub fn zoom_step(&self, zoom_in: bool) {
        self.change_zoom(|zoom| zoom.step(true, zoom_in));
    }

    fn zoom_reset(&self) {
        self.change_zoom(|zoom| zoom.reset(true));
    }

    /// The preview was zoomed with the mouse or touchpad.
    pub fn preview_zoomed(&self, factor: f64) {
        let app = self.scale();
        self.change_zoom(|zoom| *zoom = Zoom::new(zoom.ui_scale, factor / app));
        self.preview.set_zoom(self.reading_scale());
    }
}

fn system_scale() -> f64 {
    // SAFETY: a query.
    f64::from(unsafe { GetDpiForSystem() }.max(96)) / 96.0
}

/// 12345 as "12,345".
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::changed_text_range;

    fn changed(before: &str, after: &str) -> Option<(usize, usize)> {
        changed_text_range(&before.encode_utf16().collect::<Vec<_>>(), &after.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn direction_rechecks_all_pasted_paragraphs() {
        let pasted = "سلام\nEnglish\nفارسی";
        assert_eq!(
            changed("before\nafter", &format!("before\n{pasted}after")),
            Some((7, 7 + pasted.encode_utf16().count()))
        );
        assert_eq!(changed("same", "same"), None);
    }

    #[test]
    fn direction_rechecks_deletions_and_trailing_empty_lines() {
        assert_eq!(changed("سلام\nEnglish", "سلامEnglish"), Some((4, 4)));
        assert_eq!(changed("سلام", ""), Some((0, 0)));
        assert_eq!(changed("سلام", "سلام\n"), Some((4, 5)));
        assert_eq!(changed("😀سلام", "😀Hello"), Some((2, 7)));
    }
}
