//! The floating panel beside the tray icon. It stays open, above other windows, until it
//! is closed. Transparency fades the whole panel.

use std::cell::Cell;
use std::rc::Rc;

use blankr_core::theme::{ACCENT, CHROME, IDLE_TAB, Rgba, SECONDARY_TEXT, SELECTED_TAB, SEPARATOR, TEXT};
use blankr_ui::win::windows::Win32::Foundation::{COLORREF, HWND, LRESULT, POINT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use blankr_ui::win::windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::{
    Align, Button, Font, Surface, WindowSpec, after, blend, client_size, colorref, create_window, cursor_position,
    dpi_scale, icon_font, invalidate, move_window, redraw_all, surface_message, test_directory, text_width, themed,
    tooltip,
};

use super::app::Page;

pub const WIDTH: f64 = 380.0;
pub const HEIGHT: f64 = 500.0;
pub const HEADER: f64 = 44.0;
/// The gap between the panel and the edge of the screen.
const MARGIN: f64 = 8.0;
/// How opaque the panel is at the most transparent setting; fainter would be unreadable.
const FAINTEST: f64 = 0.55;

const TABS: [(&str, Page); 3] = [("Quick Notes", Page::Notes), ("Clipboard", Page::Clipboard), ("Other", Page::Other)];

struct Look {
    page: Cell<Page>,
    scale: Cell<f64>,
}

pub struct PanelWindow {
    pub hwnd: HWND,
    header: Surface,
    tabs: [Button; 3],
    gear: Button,
    look: Rc<Look>,
}

impl PanelWindow {
    pub fn new() -> PanelWindow {
        let quiet = test_directory().is_some();
        let topmost = if quiet { WINDOW_EX_STYLE::default() } else { WS_EX_TOPMOST };
        let hwnd = create_window(
            WindowSpec {
                class: "Blankr.Panel",
                title: "Blankr. Panel",
                style: WS_POPUP | WS_CLIPCHILDREN,
                ex_style: topmost | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                frame: RECT { left: 0, top: 0, right: 380, bottom: 500 },
                parent: None,
            },
            Box::new(|hwnd, message, wparam: WPARAM, lparam| match message {
                WM_ACTIVATE => {
                    let active = wparam.0 & 0xFFFF != 0;
                    after(0.0, move || {
                        super::with(|app| if active { app.became_key() } else { app.resigned_key() });
                    });
                    None
                }
                WM_CLOSE => {
                    super::with(|app| app.hide());
                    Some(LRESULT(0))
                }
                // The panel places itself; only its contents need to follow.
                WM_DPICHANGED => {
                    after(0.0, || {
                        super::with(|app| app.rescaled());
                    });
                    Some(LRESULT(0))
                }
                _ => surface_message(hwnd, message, wparam, lparam, &|canvas| {
                    canvas.fill(canvas.bounds(), themed(CHROME));
                }),
            }),
        );
        // SAFETY: appearance of this program's window.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corners).cast(),
                size_of_val(&corners) as u32,
            );
        }
        let look = Rc::new(Look { page: Cell::new(Page::Notes), scale: Cell::new(1.0) });
        let painted = look.clone();
        let header = Surface::new(
            hwnd,
            move |canvas| {
                let chrome = themed(CHROME);
                canvas.fill(canvas.bounds(), chrome);
                let mut line = canvas.bounds();
                line.top = line.bottom - 1;
                canvas.fill(line, blend(themed(SEPARATOR), chrome));
                // The trough the tabs sit in.
                let scale = painted.scale.get();
                let (left, width) = tab_span(scale, canvas.width);
                let top = (canvas.height - (28.0 * scale) as i32) / 2;
                let trough = RECT {
                    left: left - (2.0 * scale) as i32,
                    top,
                    right: left + width + (2.0 * scale) as i32,
                    bottom: top + (28.0 * scale) as i32,
                };
                canvas.round(trough, 7.0 * scale, blend(themed(IDLE_TAB), chrome));
            },
            |_, _, _, _| None,
        );
        let tabs = TABS.map(|(title, page)| {
            let look = look.clone();
            Button::new(header.hwnd, title, move |canvas, state| {
                let scale = look.scale.get();
                let chrome = themed(CHROME);
                let trough = blend(themed(IDLE_TAB), chrome);
                canvas.fill(canvas.bounds(), trough);
                let selected = look.page.get() == page;
                if selected {
                    canvas.round(canvas.bounds(), 5.0 * scale, blend(themed(SELECTED_TAB), chrome));
                    canvas.outline(canvas.bounds(), 5.0 * scale, blend(themed(SEPARATOR), chrome), 1.0);
                } else if state.hover {
                    canvas.round(canvas.bounds(), 5.0 * scale, Rgba { a: 0.06, ..themed(TEXT) });
                }
                if state.focused {
                    canvas.outline(canvas.bounds(), 5.0 * scale, themed(ACCENT), scale.max(1.0));
                }
                let font = if selected { Font::semibold(12.0 * scale) } else { Font::ui(12.0 * scale) };
                let color = themed(if selected { TEXT } else { SECONDARY_TEXT });
                canvas.text(title, canvas.bounds(), &font, color, Align::Center);
            })
            .on_click(move || {
                super::with(|app| app.show(page));
            })
        });
        let painted = look.clone();
        let gear = Button::new(header.hwnd, "Settings", move |canvas, state| {
            let scale = painted.scale.get();
            let chrome = themed(CHROME);
            canvas.fill(canvas.bounds(), chrome);
            let active = painted.page.get() == Page::Settings;
            let accent = themed(ACCENT);
            if active {
                canvas.round(canvas.bounds(), 5.0 * scale, Rgba { a: 0.12, ..accent });
            }
            if state.hover || state.pressed {
                canvas.round(canvas.bounds(), 5.0 * scale, Rgba { a: 0.07, ..themed(TEXT) });
            }
            if state.focused {
                canvas.outline(canvas.bounds(), 5.0 * scale, accent, scale.max(1.0));
            }
            let tint = if active { accent } else { themed(SECONDARY_TEXT) };
            canvas.text("\u{E713}", canvas.bounds(), &icon_font(14.0 * scale), tint, Align::Center);
        })
        .on_click(|| {
            super::with(|app| app.toggle_settings());
        });
        tooltip(gear.hwnd, "Settings (Ctrl+,)");
        PanelWindow { hwnd, header, tabs, gear, look }
    }

    pub fn scale(&self) -> f64 {
        self.look.scale.get()
    }

    /// The area below the header, where pages go: left, top, width, height.
    pub fn page_area(&self) -> (i32, i32, i32, i32) {
        let (width, height) = client_size(self.hwnd);
        let top = (HEADER * self.scale()).round() as i32;
        (0, top, width, (height - top).max(0))
    }

    /// Positions the header for the display the panel is on.
    pub fn layout(&self) {
        let scale = dpi_scale(self.hwnd);
        self.look.scale.set(scale);
        let px = |v: f64| (v * scale).round() as i32;
        let (width, _) = client_size(self.hwnd);
        move_window(self.header.hwnd, 0, 0, width, px(HEADER));
        let (mut x, _) = tab_span(scale, width);
        for (button, (title, _)) in self.tabs.iter().zip(TABS) {
            let tab = tab_width(title, scale);
            button.place(x, px(HEADER / 2.0 - 12.0), tab, px(24.0));
            x += tab;
        }
        self.gear.place(width - px(36.0), px(9.0), px(26.0), px(26.0));
        redraw_all(self.hwnd);
    }

    pub fn show_page(&self, page: Page) {
        self.look.page.set(page);
        self.tabs.iter().for_each(|t| invalidate(t.hwnd));
        invalidate(self.gear.hwnd);
    }

    pub fn set_background_opacity(&self, opacity: f64) {
        let alpha = ((FAINTEST + (1.0 - FAINTEST) * opacity.clamp(0.0, 1.0)) * 255.0).round() as u8;
        // SAFETY: this program's layered window.
        unsafe {
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA);
        }
    }

    pub fn theme_changed(&self) {
        let border = colorref(blend(themed(SEPARATOR), themed(CHROME)));
        // SAFETY: a color attribute of this window (Windows 11; ignored before).
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_BORDER_COLOR,
                std::ptr::from_ref(&border).cast(),
                size_of::<COLORREF>() as u32,
            );
        }
        redraw_all(self.hwnd);
    }

    pub fn visible(&self) -> bool {
        blankr_ui::win::is_visible(self.hwnd)
    }

    /// Opens beside the tray icon, on that screen, whichever edge the taskbar is on.
    pub fn place_near(&self, icon: Option<RECT>) {
        let anchor = icon.map(|r| POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 });
        let point = anchor.unwrap_or_else(cursor_position);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut other) = (96, 96);
        // SAFETY: queries about the screen under a point.
        unsafe {
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(monitor, &mut info);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        }
        let scale = f64::from(dpi.max(96)) / 96.0;
        let px = |v: f64| (v * scale).round() as i32;
        let area = info.rcWork;
        let margin = px(MARGIN);
        let width = px(WIDTH);
        let height = px(HEIGHT).min(area.bottom - area.top - 2 * margin);
        let rightmost = area.right - width - margin;
        let x =
            anchor.map_or(rightmost, |a| a.x - width / 2).clamp(area.left + margin, rightmost.max(area.left + margin));
        // Against the top edge only when the icon is up there.
        let low = anchor.is_none_or(|a| a.y > (area.top + area.bottom) / 2);
        let y = if low { area.bottom - height - margin } else { area.top + margin };
        // Twice: moving to a screen with other scaling can resize the window on the way.
        move_window(self.hwnd, x, y, width, height);
        move_window(self.hwnd, x, y, width, height);
    }

    pub fn show(&self) {
        // SAFETY: showing this program's window.
        unsafe {
            if test_directory().is_some() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }

    pub fn take_keyboard(&self) {
        if self.visible() && test_directory().is_none() {
            // SAFETY: bringing this program's window forward.
            unsafe {
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }

    pub fn hide(&self) {
        blankr_ui::win::show(self.hwnd, false);
    }

    pub fn has_keyboard(&self) -> bool {
        // SAFETY: a query.
        unsafe { GetForegroundWindow() == self.hwnd }
    }
}

fn tab_width(title: &str, scale: f64) -> i32 {
    (text_width(title, &Font::semibold(12.0 * scale)) + 22.0 * scale).round() as i32
}

/// Where the row of tabs starts and how wide it is, centered in the header.
fn tab_span(scale: f64, width: i32) -> (i32, i32) {
    let total: i32 = TABS.iter().map(|(title, _)| tab_width(title, scale)).sum();
    ((width - total) / 2, total)
}
