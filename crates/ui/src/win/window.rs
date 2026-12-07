//! Windows, the message loop, menus, theme and display scaling.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;

use blankr_core::theme::{Pair, Rgba};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HBRUSH, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, RDW_ALLCHILDREN,
    RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR, PCWSTR, w};

use super::glass::{self, Layer};
use super::wide;

/// A window's message handler. `None` means "do the usual thing".
pub type Handler = Box<dyn Fn(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;

pub fn instance() -> HINSTANCE {
    // SAFETY: asking for this program's own module.
    unsafe { GetModuleHandleW(None) }.map(|m| HINSTANCE(m.0)).unwrap_or_default()
}

/// Call before creating any window.
pub fn start_up() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Controls::{
        ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    };
    // SAFETY: one-time process and thread setup.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&controls);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the user data holds the handler box between WM_NCCREATE and WM_NCDESTROY.
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Rc<Handler>;
        if pointer.is_null() {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        // A copy of the handle, so the window may be destroyed while handling.
        let handler = (*pointer).clone();
        let result = handler(hwnd, message, wparam, lparam);
        if message == WM_NCDESTROY {
            let pointer = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Rc<Handler>;
            if !pointer.is_null() {
                drop(Box::from_raw(pointer));
            }
        }
        result.unwrap_or_else(|| DefWindowProcW(hwnd, message, wparam, lparam))
    }
}

/// What a new window looks like.
pub struct WindowSpec<'a> {
    pub class: &'a str,
    pub title: &'a str,
    pub style: WINDOW_STYLE,
    pub ex_style: WINDOW_EX_STYLE,
    pub frame: RECT,
    pub parent: Option<HWND>,
}

pub fn create_window(spec: WindowSpec, handler: Handler) -> HWND {
    thread_local! {
        static REGISTERED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    let class = HSTRING::from(spec.class);
    let known = REGISTERED.with(|r| r.borrow().iter().any(|c| c == spec.class));
    if !known {
        // SAFETY: a class using this module's window procedure. Resource 1 is the app icon.
        unsafe {
            let icon = LoadIconW(Some(instance()), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default();
            let registration = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(procedure),
                hInstance: instance(),
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH::default(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&registration);
        }
        REGISTERED.with(|r| r.borrow_mut().push(spec.class.to_owned()));
    }
    let boxed = Box::into_raw(Box::new(Rc::new(handler)));
    let frame = spec.frame;
    // SAFETY: the window takes ownership of the handler box and frees it when destroyed.
    unsafe {
        CreateWindowExW(
            spec.ex_style,
            &class,
            &HSTRING::from(spec.title),
            spec.style,
            frame.left,
            frame.top,
            frame.right - frame.left,
            frame.bottom - frame.top,
            spec.parent,
            None,
            Some(instance()),
            Some(boxed as *const c_void),
        )
        .expect("a window can be created")
    }
}

/// Windows' own controls that can't paint see-through; on glass each gets a layer.
const OPAQUE_CONTROLS: [&str; 5] = ["EDIT", "RICHEDIT50W", "LISTBOX", "SCROLLBAR", "msctls_trackbar32"];

/// Creates one of Windows' own controls.
pub fn create_control(class: PCWSTR, text: &str, style: u32, ex_style: WINDOW_EX_STYLE, parent: HWND) -> HWND {
    // SAFETY: a standard child control.
    let control = unsafe {
        CreateWindowExW(
            ex_style,
            class,
            &HSTRING::from(text),
            WINDOW_STYLE(style) | WS_CHILD,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance()),
            None,
        )
        .expect("a control can be created")
    };
    // SAFETY: callers name the class with a string, not a number.
    let name = unsafe { class.to_string() }.unwrap_or_default();
    if OPAQUE_CONTROLS.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
        glass::set_layer(control, Layer::Tinted);
    }
    control
}

unsafe extern "system" fn subclass_procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` is the handler box installed by `subclass`.
    unsafe {
        let handler = (*(data as *const Rc<Handler>)).clone();
        let result = handler(hwnd, message, wparam, lparam);
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass_procedure), id);
            drop(Box::from_raw(data as *mut Rc<Handler>));
        }
        result.unwrap_or_else(|| DefSubclassProc(hwnd, message, wparam, lparam))
    }
}

/// Lets `handler` see a control's messages first.
pub fn subclass(hwnd: HWND, handler: Handler) {
    thread_local! {
        static NEXT: Cell<usize> = const { Cell::new(1) };
    }
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    let boxed = Box::into_raw(Box::new(Rc::new(handler)));
    // SAFETY: the box is freed when the control is destroyed.
    unsafe {
        let _ = SetWindowSubclass(hwnd, Some(subclass_procedure), id, boxed as usize);
    }
}

pub fn send(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: callers pass the argument types the message documents.
    unsafe { SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

/// Sends a message whose last argument points at `value`.
pub fn send_ref<T>(hwnd: HWND, message: u32, wparam: usize, value: &mut T) -> isize {
    send(hwnd, message, wparam, std::ptr::from_mut(value) as isize)
}

pub fn window_text(hwnd: HWND) -> String {
    // SAFETY: the buffer is sized from the reported length.
    unsafe {
        let length = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buffer = vec![0u16; length + 1];
        let read = GetWindowTextW(hwnd, &mut buffer).max(0) as usize;
        String::from_utf16_lossy(&buffer[..read])
    }
}

pub fn set_window_text(hwnd: HWND, text: &str) {
    // SAFETY: a zero-terminated string.
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
    }
}

pub fn move_window(hwnd: HWND, x: i32, y: i32, width: i32, height: i32) {
    // SAFETY: repositioning without changing z-order or focus.
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, width.max(0), height.max(0), SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

pub fn show(hwnd: HWND, visible: bool) {
    // SAFETY: showing or hiding without activating.
    unsafe {
        let _ = ShowWindow(hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
    }
}

pub fn is_visible(hwnd: HWND) -> bool {
    // SAFETY: a query.
    unsafe { IsWindowVisible(hwnd).as_bool() }
}

pub fn focus(hwnd: HWND) {
    // SAFETY: moving the keyboard to a window of this thread.
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd));
    }
}

pub fn focused() -> HWND {
    // SAFETY: a query.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() }
}

pub fn destroy(hwnd: HWND) {
    // SAFETY: destroying a window of this thread.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

pub fn quit_loop() {
    // SAFETY: ends this thread's message loop.
    unsafe { PostQuitMessage(0) };
}

pub fn invalidate(hwnd: HWND) {
    // SAFETY: asking for a repaint.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Repaints a window and everything in it, frames included.
pub fn redraw_all(hwnd: HWND) {
    // SAFETY: asking for a repaint.
    unsafe {
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME);
    }
}

pub fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut area = RECT::default();
    // SAFETY: a valid out parameter.
    unsafe {
        let _ = GetClientRect(hwnd, &mut area);
    }
    (area.right - area.left, area.bottom - area.top)
}

pub fn window_rect(hwnd: HWND) -> RECT {
    let mut area = RECT::default();
    // SAFETY: a valid out parameter.
    unsafe {
        let _ = GetWindowRect(hwnd, &mut area);
    }
    area
}

pub fn cursor_position() -> POINT {
    let mut point = POINT::default();
    // SAFETY: a valid out parameter.
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    point
}

/// The part of the window's screen not covered by the taskbar.
pub fn work_area(hwnd: HWND) -> RECT {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a valid out parameter.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    info.rcWork
}

/// Pixels per 96-DPI unit on the window's display.
pub fn dpi_scale(hwnd: HWND) -> f64 {
    // SAFETY: a query.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
}

pub fn px(value: f64, scale: f64) -> i32 {
    (value * scale).round() as i32
}

fn held(key: VIRTUAL_KEY) -> bool {
    // SAFETY: a query.
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

/// The modifier keys held for the message being handled.
pub fn modifiers() -> Modifiers {
    Modifiers {
        control: held(VK_CONTROL),
        shift: held(VK_SHIFT),
        alt: held(VK_MENU),
        win: held(VK_LWIN) || held(VK_RWIN),
    }
}

/// Runs the message loop until quit. `before` sees every message first and returns true
/// to swallow it (keyboard commands).
pub fn message_loop(before: impl Fn(&MSG) -> bool) {
    let mut message = MSG::default();
    // SAFETY: the standard message loop.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if before(&message) || is_dialog_message(&message) {
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

thread_local! {
    static DIALOGS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

/// A modeless dialog (Find, Replace) that should get its usual keyboard handling.
pub fn watch_dialog(hwnd: HWND) {
    DIALOGS.with(|d| d.borrow_mut().push(hwnd));
}

fn is_dialog_message(message: &MSG) -> bool {
    let dialogs = DIALOGS.with(|d| {
        // SAFETY: a query.
        d.borrow_mut().retain(|h| unsafe { IsWindow(Some(*h)).as_bool() });
        d.borrow().clone()
    });
    // SAFETY: a live dialog and the current message.
    dialogs.into_iter().any(|dialog| unsafe { IsDialogMessageW(dialog, message).as_bool() })
}

// Theme

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(true) };
}

pub fn dark() -> bool {
    DARK.with(Cell::get)
}

/// The color for the current theme.
pub fn themed(pair: Pair) -> Rgba {
    pair.get(dark())
}

pub fn colorref(color: Rgba) -> COLORREF {
    COLORREF(u32::from(color.r) | u32::from(color.g) << 8 | u32::from(color.b) << 16)
}

/// Switches the program's menus between light and dark. Windows offers this only through
/// two unnamed functions in uxtheme.dll that many programs rely on; if they ever go,
/// menus simply stay light.
fn set_menu_theme(dark: bool) {
    // SAFETY: ordinals 135 (SetPreferredAppMode) and 136 (FlushMenuThemes), present since
    // Windows 10 1903, with these signatures.
    unsafe {
        let Ok(library) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        if let Some(set) = GetProcAddress(library, PCSTR(std::ptr::without_provenance(135))) {
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            // 2 forces dark, 3 forces light.
            set(if dark { 2 } else { 3 });
        }
        if let Some(flush) = GetProcAddress(library, PCSTR(std::ptr::without_provenance(136))) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

pub fn set_dark_mode(on: bool) {
    DARK.with(|d| d.set(on));
    set_menu_theme(on);
}

/// Reads plain text without changing the clipboard.
pub fn clipboard_text(owner: HWND) -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: clipboard memory stays locked while read; every successful open is closed.
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let text = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let memory = HGLOBAL(handle.0);
            let size = GlobalSize(memory) / 2;
            if size == 0 {
                return None;
            }
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(pointer, size);
            let end = units.iter().position(|&unit| unit == 0).unwrap_or(size);
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        })();
        let _ = CloseClipboard();
        text
    }
}

/// Replaces the clipboard with plain text.
pub fn set_clipboard_text(owner: HWND, text: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let units = wide(text);
    // SAFETY: the memory is filled while locked and owned by the clipboard once set.
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) else { return false };
        let target = GlobalLock(memory).cast::<u16>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            return false;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
        let _ = GlobalUnlock(memory);
        if OpenClipboard(Some(owner)).is_err() {
            let _ = GlobalFree(Some(memory));
            return false;
        }
        let set = EmptyClipboard().is_ok() && SetClipboardData(CF_UNICODETEXT, Some(HANDLE(memory.0))).is_ok();
        let _ = CloseClipboard();
        if !set {
            let _ = GlobalFree(Some(memory));
        }
        set
    }
}

/// Gives a control's scroll bars the current theme.
pub fn style_scrollbars(hwnd: HWND) {
    let name = if dark() { w!("DarkMode_Explorer") } else { w!("Explorer") };
    // SAFETY: a theme name Windows knows; unknown ones are ignored.
    unsafe {
        let _ = windows::Win32::UI::Controls::SetWindowTheme(hwnd, name, None);
    }
}

// Menus and messages

/// One line of a popup menu.
pub enum MenuItem<'a> {
    Command { id: u32, title: &'a str, checked: bool, enabled: bool },
    Separator,
}

impl<'a> MenuItem<'a> {
    pub fn new(id: u32, title: &'a str) -> Self {
        MenuItem::Command { id, title, checked: false, enabled: true }
    }
}

/// Shows a menu at a screen position and returns what was chosen.
pub fn popup_menu(owner: HWND, at: POINT, items: &[MenuItem]) -> Option<u32> {
    // SAFETY: the menu lives only for this call.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for item in items {
            match item {
                MenuItem::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                }
                MenuItem::Command { id, title, checked, enabled } => {
                    let mut flags = MF_STRING;
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    if !*enabled {
                        flags |= MF_GRAYED;
                    }
                    let title = wide(title);
                    let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(title.as_ptr()));
                }
            }
        }
        // Needed for the menu to close when clicking elsewhere (notably from the tray).
        let _ = SetForegroundWindow(owner);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, owner, None);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        u32::try_from(chosen.0).ok().filter(|&id| id != 0)
    }
}

pub fn alert(owner: Option<HWND>, message: &str, detail: &str) {
    let text = HSTRING::from(format!("{message}\n\n{detail}"));
    // SAFETY: a plain message box.
    unsafe {
        MessageBoxW(owner, &text, &HSTRING::from(crate::product().name), MB_OK | MB_ICONWARNING);
    }
}

pub fn beep() {
    // SAFETY: the default system sound.
    unsafe {
        let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_OK);
    }
}

/// Opens an address, file or settings page with whatever handles it.
pub fn shell_open(target: &str) {
    // SAFETY: opening a string with the default verb.
    unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL);
    }
}

/// Asks for files to open.
pub fn choose_files(owner: HWND, title: &str, filters: &[(&str, &str)]) -> Vec<std::path::PathBuf> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };
    let names: Vec<(HSTRING, HSTRING)> = filters.iter().map(|(n, p)| (HSTRING::from(*n), HSTRING::from(*p))).collect();
    let specs: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .map(|(n, p)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) })
        .collect();
    let mut chosen = Vec::new();
    // SAFETY: the standard open dialog; returned strings are freed after reading.
    let _ = (|| -> windows::core::Result<()> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            if !specs.is_empty() {
                dialog.SetFileTypes(&specs)?;
            }
            dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
            dialog.Show(Some(owner))?;
            let results = dialog.GetResults()?;
            for i in 0..results.GetCount()? {
                let path = results.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                if let Ok(text) = path.to_string() {
                    chosen.push(std::path::PathBuf::from(text));
                }
                CoTaskMemFree(Some(path.0.cast_const().cast()));
            }
        }
        Ok(())
    })();
    chosen
}

/// Holds a named lock; `None` when another copy already has it.
pub struct Instance(#[allow(dead_code)] windows::Win32::Foundation::HANDLE);

pub fn single_instance(name: &str) -> Option<Instance> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    // SAFETY: a named mutex held until the process ends.
    unsafe {
        let handle = CreateMutexW(None, false, &HSTRING::from(format!("Local\\{name}"))).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(Instance(handle))
    }
}
