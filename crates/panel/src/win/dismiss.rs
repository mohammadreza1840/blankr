//! Closing the open panel when something else by the clock is clicked: another program's
//! tray icon, the hidden-icons flyout or one of Windows' own buttons there. Clicks on the
//! panel, other windows, the desktop and the taskbar's app buttons leave it open.
//!
//! Only while the panel is open does Windows tell the hidden window about mouse buttons
//! (raw input, which only observes). Nothing is hooked, delayed or recorded.

use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use blankr_ui::win::windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
    RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_ROOT, GetAncestor, GetClassNameW, GetWindowRect, RI_MOUSE_LEFT_BUTTON_DOWN,
    RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN, WindowFromPoint,
};
use blankr_ui::win::windows::core::{PCWSTR, w};
use blankr_ui::win::{cursor_position, from_wide};

/// Starts or stops hearing about mouse buttons, for the window `hub`.
pub fn watch(hub: HWND, on: bool) {
    let mouse = RAWINPUTDEVICE {
        // The generic desktop page's mouse.
        usUsagePage: 0x01,
        usUsage: 0x02,
        // INPUTSINK: also while other programs are in front.
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { hub } else { HWND::default() },
    };
    // SAFETY: one structure of the size passed.
    let result = unsafe { RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32) };
    if let Err(error) = result
        && on
    {
        eprintln!("{}: watching for clicks failed: {error}", blankr_ui::product().name);
    }
}

/// Whether a `WM_INPUT` message is a mouse button going down.
fn pressed(lparam: LPARAM) -> bool {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: a buffer of the size stated, for the handle the message carries.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(lparam.0 as *mut _),
            RID_INPUT,
            Some(std::ptr::from_mut(&mut input).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 {
        return false;
    }
    // SAFETY: the header says the data is a mouse's.
    let buttons = u32::from(unsafe { input.data.mouse.Anonymous.Anonymous.usButtonFlags });
    buttons & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    // SAFETY: a buffer of the length passed.
    unsafe {
        GetClassNameW(window, &mut name);
    }
    from_wide(&name)
}

fn contains(area: RECT, point: POINT) -> bool {
    point.x >= area.left && point.x < area.right && point.y >= area.top && point.y < area.bottom
}

/// Whether the point is inside the taskbar's child of that class.
fn inside(taskbar: HWND, class: PCWSTR, point: POINT) -> bool {
    // SAFETY: queries about another program's windows, which may have gone.
    unsafe {
        let Ok(child) = FindWindowExW(Some(taskbar), None, class, None) else { return false };
        let mut area = RECT::default();
        GetWindowRect(child, &mut area).is_ok() && contains(area, point)
    }
}

/// Whether the point is over the notification area or the flyout of hidden icons.
fn in_notification_area(point: POINT) -> bool {
    // SAFETY: queries about whatever window is under a point.
    let window = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
    if window.is_invalid() {
        return false;
    }
    match class_of(window).as_str() {
        // The rest of the taskbar holds Start and the apps' own buttons.
        "Shell_TrayWnd" => inside(window, w!("TrayNotifyWnd"), point),
        // Taskbars on other screens have only some of these.
        "Shell_SecondaryTrayWnd" => {
            inside(window, w!("TrayNotifyWnd"), point) || inside(window, w!("ClockButton"), point)
        }
        // Hidden icons: Windows 10's flyout, then Windows 11's.
        "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" => true,
        _ => false,
    }
}

/// Whether this `WM_INPUT` is a click on something else by the clock. `own` is where this
/// program's icon is.
pub fn clicked_elsewhere_in_tray(lparam: LPARAM, own: Option<RECT>) -> bool {
    if !pressed(lparam) {
        return false;
    }
    let at = cursor_position();
    in_notification_area(at) && !own.is_some_and(|area| contains(area, at))
}
