//! The editor's own title bar. Windows' bar can't carry the window's tint, so the whole
//! window is drawn here and shows one even sheet of glass.
//!
//! The strip behaves as a title bar in every other way: it drags and maximizes the
//! window, the top edge resizes it, and Windows is told where the three buttons are, so
//! hovering over Maximize offers the snap layouts. The buttons are real buttons for
//! screen readers and automation, but the mouse reaches them through the window.

use std::cell::Cell;
use std::rc::Rc;

use blankr_core::theme::{Rgba, TEXT, rgb};
use blankr_ui::product;
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Gdi::ScreenToClient;
use blankr_ui::win::windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::{
    Align, Button, Canvas, Font, client_size, icon_font, ink, invalidate, move_window, set_window_text, show, subclass,
    themed, window_fill, window_rect, window_text,
};

/// Height and button width in design units, which follow the display's scaling only.
const HEIGHT: f64 = 32.0;
const BUTTON: f64 = 46.0;
const WM_NCMOUSELEAVE: u32 = 0x02A2;

/// The buttons, left to right, by what Windows calls their places.
const BUTTONS: [(u32, &str); 3] = [(HTMINBUTTON, "Minimize"), (HTMAXBUTTON, "Maximize"), (HTCLOSE, "Close")];

#[derive(Default)]
struct State {
    scale: Cell<f64>,
    /// The button under the pointer, and the one being pressed.
    hover: Cell<u32>,
    pressed: Cell<u32>,
}

pub struct TitleBar {
    window: HWND,
    buttons: [Button; 3],
    state: Rc<State>,
}

fn glyph(code: u32, zoomed: bool) -> &'static str {
    match code {
        HTMINBUTTON => "\u{E921}",
        HTCLOSE => "\u{E8BB}",
        _ if zoomed => "\u{E923}",
        _ => "\u{E922}",
    }
}

fn zoomed(window: HWND) -> bool {
    // SAFETY: a query.
    unsafe { IsZoomed(window).as_bool() }
}

/// How thick the frame that resizes a window is, across and down, in pixels.
fn frame(window: HWND) -> (i32, i32) {
    // SAFETY: queries about this window's display.
    unsafe {
        let dpi = GetDpiForWindow(window);
        let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        (GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + padding, GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + padding)
    }
}

fn perform(window: HWND, code: u32) {
    let command = match code {
        HTMINBUTTON => SC_MINIMIZE,
        HTCLOSE => SC_CLOSE,
        _ if zoomed(window) => SC_RESTORE,
        _ => SC_MAXIMIZE,
    };
    // Posted, so closing happens after the click is over.
    // SAFETY: asking this program's window to do what its buttons say.
    unsafe {
        let _ = PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0));
    }
}

impl TitleBar {
    pub fn new(window: HWND) -> TitleBar {
        let state = Rc::new(State::default());
        let buttons = BUTTONS.map(|(code, name)| {
            let painted = state.clone();
            let button = Button::new(window, name, move |canvas, _| {
                let scale = painted.scale.get();
                canvas.fill(canvas.bounds(), window_fill());
                let hover = painted.hover.get() == code;
                let pressed = painted.pressed.get() == code;
                let mut color = ink(themed(TEXT));
                if code == HTCLOSE && (hover || pressed) {
                    canvas.fill(canvas.bounds(), rgb(0xC42B1C));
                    color = rgb(0xFFFFFF);
                } else if hover || pressed {
                    let strength = if pressed { 0.12 } else { 0.07 };
                    canvas.fill(canvas.bounds(), Rgba { a: strength, ..themed(TEXT) });
                }
                let symbol = glyph(code, zoomed(window));
                canvas.text(symbol, canvas.bounds(), &icon_font(10.0 * scale), color, Align::Center);
            })
            .on_click(move || perform(window, code));
            // The window answers for the mouse here.
            subclass(
                button.hwnd,
                Box::new(|_, message, _, _| (message == WM_NCHITTEST).then_some(LRESULT(HTTRANSPARENT as isize))),
            );
            button
        });
        TitleBar { window, buttons, state }
    }

    /// The strip's height in pixels.
    pub fn height(scale: f64) -> i32 {
        (HEIGHT * scale).round() as i32
    }

    /// Places the buttons, or hides them (as in full screen).
    pub fn layout(&self, scale: f64, visible: bool) {
        self.state.scale.set(scale);
        let (width, _) = client_size(self.window);
        let each = (BUTTON * scale).round() as i32;
        let height = TitleBar::height(scale);
        for (index, button) in self.buttons.iter().enumerate() {
            let left = width - each * (BUTTONS.len() - index) as i32;
            move_window(button.hwnd, left, 0, each, height);
            show(button.hwnd, visible);
            invalidate(button.hwnd);
        }
        // Screen readers hear what the middle button will do.
        let name = if zoomed(self.window) { "Restore" } else { "Maximize" };
        if window_text(self.buttons[1].hwnd) != name {
            set_window_text(self.buttons[1].hwnd, name);
        }
        invalidate(self.window);
    }

    /// The name in the strip, painted with the window's background.
    pub fn paint(&self, canvas: &Canvas) {
        let scale = self.state.scale.get();
        let area = RECT {
            left: (14.0 * scale).round() as i32,
            top: 0,
            right: canvas.width - (BUTTON * scale * BUTTONS.len() as f64).round() as i32,
            bottom: TitleBar::height(scale),
        };
        canvas.text(product().name, area, &Font::ui(12.0 * scale), ink(themed(TEXT)), Align::Left);
    }

    /// Which part of the window a screen point is on, where Windows' own answer was
    /// "the client area".
    fn hit(&self, screen: POINT) -> u32 {
        let scale = self.state.scale.get();
        let area = window_rect(self.window);
        let (across, down) = frame(self.window);
        if !zoomed(self.window) && screen.y < area.top + down {
            return if screen.x < area.left + across {
                HTTOPLEFT
            } else if screen.x >= area.right - across {
                HTTOPRIGHT
            } else {
                HTTOP
            };
        }
        let mut at = screen;
        // SAFETY: converting a point to this window's coordinates.
        unsafe {
            let _ = ScreenToClient(self.window, &mut at);
        }
        if at.y >= TitleBar::height(scale) {
            return HTCLIENT;
        }
        let (width, _) = client_size(self.window);
        let each = (BUTTON * scale).round() as i32;
        let from_right = width - at.x;
        match (from_right > 0).then(|| (from_right - 1) / each.max(1)) {
            Some(0) => HTCLOSE,
            Some(1) => HTMAXBUTTON,
            Some(2) => HTMINBUTTON,
            _ => HTCAPTION,
        }
    }

    fn set_state(&self, hover: u32, pressed: u32) {
        let old = (self.state.hover.replace(hover), self.state.pressed.replace(pressed));
        if old != (hover, pressed) {
            self.buttons.iter().for_each(|b| invalidate(b.hwnd));
        }
    }

    /// The window's messages about its frame. `full_screen` leaves it frameless.
    pub fn message(&self, message: u32, wparam: WPARAM, lparam: LPARAM, full_screen: bool) -> Option<LRESULT> {
        let window = self.window;
        let code = wparam.0 as u32;
        let is_button = BUTTONS.iter().any(|(b, _)| *b == code);
        match message {
            // The usual frame at the sides and bottom; at the top, the window's own strip.
            WM_NCCALCSIZE if wparam.0 != 0 && !full_screen => {
                // SAFETY: Windows passes these parameters when the first argument is set.
                let parameters = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                let top = parameters.rgrc[0].top;
                // SAFETY: the usual handling of this message.
                let result = unsafe { DefWindowProcW(window, message, wparam, lparam) };
                if result.0 != 0 {
                    return Some(result);
                }
                // A maximized window reaches past the screen by its frame.
                parameters.rgrc[0].top = top + if zoomed(window) { frame(window).1 } else { 0 };
                Some(LRESULT(0))
            }
            WM_NCHITTEST if !full_screen => {
                // SAFETY: the usual handling of this message.
                let usual = unsafe { DefWindowProcW(window, message, wparam, lparam) };
                if usual.0 != HTCLIENT as isize {
                    return Some(usual);
                }
                let at = POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) };
                Some(LRESULT(self.hit(at) as isize))
            }
            WM_NCMOUSEMOVE => {
                let pressed = self.state.pressed.get();
                self.set_state(if is_button { code } else { 0 }, if pressed == code { pressed } else { 0 });
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: window,
                    dwHoverTime: 0,
                };
                // SAFETY: asking to be told when the pointer leaves the frame.
                unsafe {
                    let _ = TrackMouseEvent(&mut track);
                }
                None
            }
            WM_NCMOUSELEAVE | WM_MOUSEMOVE => {
                self.set_state(0, 0);
                None
            }
            // The usual handling would draw old-style buttons and wait for the mouse.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button => {
                self.set_state(code, code);
                Some(LRESULT(0))
            }
            WM_NCLBUTTONUP if is_button => {
                let pressed = self.state.pressed.get();
                self.set_state(code, 0);
                if pressed == code {
                    perform(window, code);
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
