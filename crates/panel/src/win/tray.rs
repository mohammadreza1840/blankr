//! The icon in the system tray (the notification area).

use std::cell::OnceCell;

use blankr_ui::win::windows::Win32::Foundation::{HWND, POINT, RECT};
use blankr_ui::win::windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW,
    RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, WM_APP,
};
use blankr_ui::win::windows::core::{PCWSTR, w};
use blankr_ui::win::{after, instance};

/// The message the tray icon sends its window.
pub const MESSAGE: u32 = WM_APP + 1;
/// Events of a version 4 icon: clicked, or chosen with the keyboard.
pub const SELECT: u32 = 0x0400;
pub const KEY_SELECT: u32 = 0x0401;
const ID: u32 = 1;

/// Sent to every window when the taskbar is created again (after Explorer restarts).
pub fn taskbar_created() -> u32 {
    // SAFETY: registering returns the same number each time.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// The application's own icon, at the size the tray wants.
fn app_icon() -> HICON {
    thread_local! {
        static ICON: OnceCell<isize> = const { OnceCell::new() };
    }
    HICON(ICON.with(|icon| *icon.get_or_init(|| load_icon().0 as isize)) as *mut _)
}

fn load_icon() -> HICON {
    // SAFETY: loading an icon that lives as long as the program.
    unsafe {
        let own = LoadImageW(
            Some(instance()),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        );
        match own {
            Ok(handle) => HICON(handle.0),
            // Development builds have no icon of their own.
            Err(_) => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        }
    }
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: ID, ..Default::default() }
}

fn described(window: HWND, tip: &str) -> NOTIFYICONDATAW {
    let mut data = data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = MESSAGE;
    data.hIcon = app_icon();
    let length = data.szTip.len() - 1;
    for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(length)) {
        *slot = unit;
    }
    data
}

/// Adds the icon. The taskbar may not be ready just after signing in, so it tries again.
pub fn add(window: HWND, tip: String, attempts: u32) {
    let icon = described(window, &tip);
    // SAFETY: a filled-in structure.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &icon).as_bool() {
            let mut version = data(window);
            version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &version);
        } else if attempts > 0 {
            after(2.0, move || add(window, tip, attempts - 1));
        }
    }
}

pub fn update(window: HWND, tip: &str) {
    // SAFETY: a filled-in structure.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &described(window, tip));
    }
}

pub fn remove(window: HWND) {
    // SAFETY: removing this program's icon.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(window));
    }
}

/// Where the icon is on screen, if Windows will say.
pub fn position(window: HWND) -> Option<RECT> {
    let identifier = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: window,
        uID: ID,
        ..Default::default()
    };
    // SAFETY: a filled-in structure.
    unsafe { Shell_NotifyIconGetRect(&identifier) }.ok()
}

/// The screen point carried by a version 4 event.
pub fn event_point(wparam: usize) -> POINT {
    POINT { x: i32::from(wparam as i16), y: i32::from((wparam >> 16) as i16) }
}
