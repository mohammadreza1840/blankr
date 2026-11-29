//! The system's appearance, and glass behind title bars, tabs and toolbars.
//!
//! Windows 11 draws the frosted material itself, in the parts of a window the frame is
//! extended into; this program only lays a black or white tint over it. Ordinary
//! controls can't draw over that material, so the places where text is read and written
//! stay solid. Older versions of Windows keep every window solid.

use std::cell::Cell;
use std::ffi::c_void;

use blankr_core::theme::{self, Rgba, blend};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_SETTINGCHANGE,
};
use windows::core::{BOOL, PCWSTR, w};

use super::window::{colorref, dark, themed};

/// "Use the usual caption color", which lets the material show in the title bar.
const DEFAULT_COLOR: COLORREF = COLORREF(0xFFFF_FFFF);

thread_local! {
    static CHOSEN: Cell<u8> = const { Cell::new(0) };
    /// False once Windows has turned the material down.
    static SUPPORTED: Cell<bool> = const { Cell::new(true) };
}

/// A yes-or-no choice from Settings → Personalization → Colors.
fn personal_setting(name: PCWSTR) -> Option<bool> {
    let (mut value, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: reading one number into a buffer of its size.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut value).cast::<c_void>()),
            Some(&mut size),
        )
    };
    read.is_ok().then_some(value != 0)
}

/// Whether apps are asked to be dark.
pub fn system_dark() -> bool {
    personal_setting(w!("AppsUseLightTheme")) == Some(false)
}

/// Whether a message says the light or dark choice, or the transparency one, changed.
pub fn is_appearance_change(message: u32, lparam: LPARAM) -> bool {
    if message != WM_SETTINGCHANGE || lparam.0 == 0 {
        return false;
    }
    // SAFETY: for this message a non-zero argument points to a terminated string.
    let area = unsafe { PCWSTR(lparam.0 as *const u16).to_string() };
    area.is_ok_and(|area| area == "ImmersiveColorSet")
}

fn high_contrast() -> bool {
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: filling a structure of the stated size.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some(std::ptr::from_mut(&mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// A color for text and symbols that may sit on glass: the same shade it has on the
/// solid background, drawn opaque so it stays legible whatever is behind.
pub fn ink(color: Rgba) -> Rgba {
    blend(color, themed(theme::BASE))
}

/// Why glass can or can't be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassSupport {
    Yes,
    /// This version of Windows has no such material.
    No,
    /// Transparency effects are off, or high contrast is on.
    TurnedOff,
}

pub fn glass_support() -> GlassSupport {
    if !SUPPORTED.get() {
        GlassSupport::No
    } else if personal_setting(w!("EnableTransparency")) == Some(false) || high_contrast() {
        GlassSupport::TurnedOff
    } else {
        GlassSupport::Yes
    }
}

/// The chosen transparency, 0 (solid) to 100. Windows then show it with [`apply_glass`].
pub fn set_glass_transparency(transparency: u8) {
    CHOSEN.set(transparency.min(theme::glass::MAXIMUM));
}

/// The transparency in effect.
fn level() -> u8 {
    if glass_support() == GlassSupport::Yes { CHOSEN.get() } else { 0 }
}

/// The background of title bars, tabs and toolbars: solid, or a tint over the material.
pub fn frame_fill() -> Rgba {
    Rgba { a: theme::glass::frame_tint(level()) as f32, ..themed(theme::BASE) }
}

fn set_attribute<T>(window: HWND, attribute: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE, value: &T) -> bool {
    // SAFETY: a window attribute of the stated size. Unknown ones are refused.
    unsafe { DwmSetWindowAttribute(window, attribute, std::ptr::from_ref(value).cast(), size_of::<T>() as u32).is_ok() }
}

/// Where a window shows the material: these many pixels in from each edge.
#[derive(Debug, Clone, Copy, Default)]
pub struct Frame {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Puts the material, or the solid base color, behind a top-level window's frame.
pub fn apply_glass(window: HWND, frame: Frame) {
    let on = level() > 0;
    set_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &BOOL::from(dark()));
    let backdrop: DWM_SYSTEMBACKDROP_TYPE = if on { DWMSBT_TRANSIENTWINDOW } else { DWMSBT_NONE };
    if !set_attribute(window, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop) {
        SUPPORTED.set(false);
    }
    let on = level() > 0;
    let margins = if on {
        MARGINS { cxLeftWidth: 0, cxRightWidth: frame.right, cyTopHeight: frame.top, cyBottomHeight: frame.bottom }
    } else {
        MARGINS::default()
    };
    // SAFETY: margins for this program's window.
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(window, &margins);
    }
    // The title bar is the same surface as the tabs below it. (Windows 11; earlier
    // versions ignore it.)
    let caption = if on { DEFAULT_COLOR } else { colorref(themed(theme::BASE)) };
    set_attribute(window, DWMWA_CAPTION_COLOR, &caption);
}
