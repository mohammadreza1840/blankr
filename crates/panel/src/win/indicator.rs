//! The small floating bar shown while recording: a red dot, the time, pause and stop.
//! It can be dragged out of the way and never appears in the video; where Windows can't
//! promise that, it isn't shown while the screen is recorded, and the tray icon alone
//! says that recording is on.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use blankr_core::theme::{Rgba, SELECTED_TAB, SEPARATOR, TEXT};
use blankr_recorder::{Display, format_elapsed, text};
use blankr_ui::product;
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use blankr_ui::win::windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::{
    Align, Button, Font, WindowSpec, after, apply_glass, create_window, destroy, icon_font, ink, invalidate, is_glass,
    label, move_window, send, set_colors, set_window_text, surface_message, test_directory, themed, window_fill,
};

use super::app::App;
use super::page::plain;
use super::recorder::{ORANGE, RED, leave_out};

const WIDTH: f64 = 176.0;
const HEIGHT: f64 = 44.0;

pub struct Indicator {
    window: HWND,
    time: HWND,
    pause: Button,
    paused: Rc<Cell<bool>>,
    scale: f64,
    shown: Cell<Option<(bool, u64)>>,
}

impl Drop for Indicator {
    fn drop(&mut self) {
        destroy(self.window);
    }
}

fn button(parent: HWND, name: &str, glyph: &'static str, tint: fn() -> Rgba, scale: f64, action: fn(&App)) -> Button {
    let made = Button::new(parent, name, |_, _| {}).on_click(move || {
        // Acting may remove this bar.
        after(0.0, move || {
            super::with(action);
        });
    });
    paint_button(&made, glyph, tint, scale);
    made
}

fn paint_button(button: &Button, glyph: &'static str, tint: fn() -> Rgba, scale: f64) {
    button.set_paint(move |canvas, state| {
        canvas.fill(canvas.bounds(), window_fill());
        let radius = 7.0 * scale;
        canvas.round(canvas.bounds(), radius, themed(SELECTED_TAB));
        canvas.outline(canvas.bounds(), radius, themed(SEPARATOR), 1.0);
        if state.hover || state.pressed {
            let strength = if state.pressed { 0.12 } else { 0.07 };
            canvas.round(canvas.bounds(), radius, Rgba { a: strength, ..themed(TEXT) });
        }
        canvas.text(glyph, canvas.bounds(), &icon_font(13.0 * scale), tint(), Align::Center);
    });
}

fn plain_text() -> Rgba {
    ink(themed(TEXT))
}

fn red() -> Rgba {
    RED
}

impl Indicator {
    /// Shows the bar at the top of `display`. While the screen is recorded, it must be
    /// kept `out_of_video`, and where that can't be done it isn't shown.
    pub fn open(display: &Display, out_of_video: bool) -> Option<Indicator> {
        let monitor = HMONITOR(display.id as usize as *mut _);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut other) = (96, 96);
        // SAFETY: queries about a screen.
        unsafe {
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return None;
            }
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        }
        let scale = f64::from(dpi.max(96)) / 96.0;
        let px = |v: f64| (v * scale).round() as i32;
        let topmost = if test_directory().is_some() { WINDOW_EX_STYLE::default() } else { WS_EX_TOPMOST };
        let paused = Rc::new(Cell::new(false));
        let dot = paused.clone();
        let title = format!("{} recording", product().name);
        let window = create_window(
            WindowSpec {
                class: "Blankr.Indicator",
                title: &title,
                // The same hidden frame as the panel's, for the same material behind it.
                style: WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN,
                // Using it leaves the keyboard with the program being recorded.
                ex_style: topmost | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                frame: RECT::default(),
                parent: None,
            },
            Box::new(move |hwnd, message, wparam: WPARAM, lparam| match message {
                // SAFETY: the usual handling of this message, drawn as active and, with
                // the -1, without Windows' own frame painted over the edges.
                WM_NCACTIVATE => Some(unsafe { DefWindowProcW(hwnd, message, WPARAM(1), LPARAM(-1)) }),
                WM_NCCALCSIZE => Some(LRESULT(0)),
                // Dragged by any part of it that isn't a button.
                WM_NCHITTEST => Some(LRESULT(HTCAPTION as isize)),
                WM_NCLBUTTONDBLCLK | WM_CLOSE => Some(LRESULT(0)),
                _ => surface_message(hwnd, message, wparam, lparam, &|canvas| {
                    canvas.fill(canvas.bounds(), window_fill());
                    let radius = 5.0 * scale;
                    let (x, y) = (18.0 * scale, f64::from(canvas.height) / 2.0);
                    let area = RECT {
                        left: (x - radius) as i32,
                        top: (y - radius) as i32,
                        right: (x + radius) as i32,
                        bottom: (y + radius) as i32,
                    };
                    canvas.round(area, radius, if dot.get() { ORANGE } else { RED });
                }),
            }),
        );
        if out_of_video && !leave_out(window, true) {
            destroy(window);
            return None;
        }
        let time = label(window, "00:00", Font::semibold(15.0 * scale), Align::Left);
        set_colors(time, themed(TEXT), plain());
        move_window(time, px(32.0), px(12.0), px(60.0), px(21.0));
        let pause = button(window, text::PAUSE, "\u{E769}", plain_text, scale, App::pause_capture);
        pause.place(px(100.0), px(7.0), px(30.0), px(30.0));
        let stop = button(window, text::STOP, "\u{E71A}", red, scale, App::stop_capture);
        stop.place(px(136.0), px(7.0), px(30.0), px(30.0));

        let area = info.rcWork;
        let (width, height) = (px(WIDTH), px(HEIGHT));
        let (x, y) = ((area.left + area.right - width) / 2, area.top + px(12.0));
        // Twice: moving to a screen with other scaling can resize the window on the way.
        move_window(window, x, y, width, height);
        move_window(window, x, y, width, height);
        // SAFETY: appearance of this program's window, shown without taking focus.
        unsafe {
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corners).cast(),
                size_of_val(&corners) as u32,
            );
            apply_glass(window);
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        if is_glass() {
            send(window, WM_NCACTIVATE, 1, 0);
        }
        Some(Indicator { window, time, pause, paused, scale, shown: Cell::new(None) })
    }

    pub fn update(&self, paused: bool, elapsed: Duration) {
        let now = (paused, elapsed.as_secs());
        let before = self.shown.replace(Some(now));
        if before == Some(now) {
            return;
        }
        set_window_text(self.time, &format_elapsed(elapsed));
        if before.is_none_or(|(was, _)| was != paused) {
            self.paused.set(paused);
            let (name, glyph) = if paused { (text::RESUME, "\u{E768}") } else { (text::PAUSE, "\u{E769}") };
            set_window_text(self.pause.hwnd, name);
            paint_button(&self.pause, glyph, plain_text, self.scale);
            invalidate(self.window);
        }
    }
}
