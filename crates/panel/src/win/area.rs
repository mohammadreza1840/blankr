//! Choosing part of a screen to record: the screen dims, a rectangle is dragged, and
//! Enter or the Record button starts. Like the panel, it never appears in the video.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blankr_core::theme::{Rgba, alpha, rgb};
use blankr_recorder::{Area, Display, text, video_size};
use blankr_ui::product;
use blankr_ui::win::windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, HMONITOR, MONITORINFO, ReleaseDC,
    SelectObject,
};
use blankr_ui::win::windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE, VK_RETURN};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::{
    Align, Button, Canvas, Font, WindowSpec, after, create_window, destroy, move_window, show, surface_message,
    test_directory, text_width,
};

use super::recorder::{RED, leave_out};

const BAR_WIDTH: f64 = 216.0;
const BAR_HEIGHT: f64 = 44.0;
/// How dark the screen outside the selection is.
const DIM: f32 = 0.4;
const PLATE: Rgba = rgb(0x1A1A1C);

type Done = Box<dyn FnOnce(Option<Area>)>;

struct Choosing {
    /// The screen's size in its own pixels, and where it lies among the screens.
    screen: (i32, i32),
    origin: POINT,
    scale: f64,
    window: Cell<isize>,
    bar: Cell<isize>,
    from: Cell<(i32, i32)>,
    to: Cell<(i32, i32)>,
    dragging: Cell<bool>,
    chosen: Cell<Option<Area>>,
    done: RefCell<Option<Done>>,
}

fn window_of(handle: &Cell<isize>) -> HWND {
    HWND(handle.get() as *mut _)
}

/// The position a mouse message carries.
fn point(lparam: LPARAM) -> (i32, i32) {
    (i32::from(lparam.0 as i16), i32::from((lparam.0 >> 16) as i16))
}

impl Choosing {
    fn selected(&self) -> RECT {
        let (a, b) = (self.from.get(), self.to.get());
        let within = |v: i32, most: i32| v.clamp(0, most);
        RECT {
            left: within(a.0.min(b.0), self.screen.0),
            top: within(a.1.min(b.1), self.screen.1),
            right: within(a.0.max(b.0), self.screen.0),
            bottom: within(a.1.max(b.1), self.screen.1),
        }
    }

    fn begin(&self, at: (i32, i32)) {
        self.from.set(at);
        self.to.set(at);
        self.dragging.set(true);
        self.chosen.set(None);
        show(window_of(&self.bar), false);
        self.render();
    }

    /// The pointer was let go: keep the area if it is large enough to record.
    fn settle(&self) {
        self.dragging.set(false);
        let corner = |(x, y): (i32, i32)| (f64::from(x), f64::from(y));
        let screen = (self.screen.0 as u32, self.screen.1 as u32);
        let area = Area::between(corner(self.from.get()), corner(self.to.get()), screen);
        self.chosen.set(area);
        if let Some(area) = area {
            let px = |v: f64| (v * self.scale).round() as i32;
            let (width, height, gap) = (px(BAR_WIDTH), px(BAR_HEIGHT), px(10.0));
            let (left, top) = (area.x as i32, area.y as i32);
            let bottom = top + area.height as i32;
            let x = (left + (area.width as i32 - width) / 2).clamp(gap, (self.screen.0 - width - gap).max(gap));
            // Inside the area when there is no room under it.
            let below = bottom + gap;
            let y = if below + height + gap > self.screen.1 { bottom - height - gap } else { below };
            let bar = window_of(&self.bar);
            move_window(bar, self.origin.x + x, self.origin.y + y.max(gap), width, height);
            show(bar, true);
        }
        self.render();
    }

    fn confirm(&self) {
        if let Some(area) = self.chosen.get() {
            self.finish(Some(area));
        }
    }

    fn finish(&self, area: Option<Area>) {
        if let Some(done) = self.done.borrow_mut().take() {
            // Afterwards: finishing destroys the window this message came from.
            after(0.0, move || done(area));
        }
    }

    fn draw(&self, canvas: &Canvas) {
        let dim = alpha(0x000000, DIM);
        let all = canvas.bounds();
        let area = self.selected();
        if area.right <= area.left || area.bottom <= area.top {
            canvas.fill(all, dim);
            let middle = (self.screen.0 / 2, (80.0 * self.scale) as i32);
            self.caption(canvas, text::DRAG_HINT_WINDOWS, middle);
            return;
        }
        canvas.fill(RECT { bottom: area.top, ..all }, dim);
        canvas.fill(RECT { top: area.bottom, ..all }, dim);
        canvas.fill(RECT { left: 0, top: area.top, right: area.left, bottom: area.bottom }, dim);
        canvas.fill(RECT { left: area.right, top: area.top, right: all.right, bottom: area.bottom }, dim);
        // Not quite clear: a fully clear pixel would let clicks through.
        canvas.fill(area, alpha(0x000000, 1.0 / 255.0));
        let line = (1.5 * self.scale).max(1.0);
        let by = line.ceil() as i32;
        let edge = RECT { left: area.left - by, top: area.top - by, right: area.right + by, bottom: area.bottom + by };
        canvas.outline(edge, 0.0, rgb(0xFFFFFF), line);
        let (width, height) = video_size((area.right - area.left) as u32, (area.bottom - area.top) as u32);
        let gap = (18.0 * self.scale) as i32;
        let y = if area.top > 2 * gap { area.top - gap } else { area.top + gap };
        self.caption(canvas, &format!("{width} \u{d7} {height}"), ((area.left + area.right) / 2, y));
    }

    /// White text on a dark plate, centred at `middle`.
    fn caption(&self, canvas: &Canvas, words: &str, middle: (i32, i32)) {
        let font = Font::ui(14.0 * self.scale);
        let width = (text_width(words, &font) + 28.0 * self.scale) as i32;
        let height = (32.0 * self.scale) as i32;
        let area = RECT {
            left: middle.0 - width / 2,
            top: middle.1 - height / 2,
            right: middle.0 + width / 2,
            bottom: middle.1 + height / 2,
        };
        canvas.round(area, 9.0 * self.scale, Rgba { a: 0.94, ..PLATE });
        canvas.text(words, area, &font, rgb(0xFFFFFF), Align::Center);
    }

    /// Draws the whole overlay and hands it to Windows with its transparency.
    fn render(&self) {
        let window = window_of(&self.window);
        let (width, height) = self.screen;
        let format = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: GDI objects are created, used and released within this call; the
        // window is this thread's.
        unsafe {
            let desktop = GetDC(None);
            let memory = CreateCompatibleDC(Some(desktop));
            let mut pixels = std::ptr::null_mut();
            if let Ok(bitmap) = CreateDIBSection(Some(desktop), &format, DIB_RGB_COLORS, &mut pixels, None, 0) {
                let previous = SelectObject(memory, bitmap.into());
                Canvas::paint(memory, RECT { left: 0, top: 0, right: width, bottom: height }, |c| self.draw(c));
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let size = SIZE { cx: width, cy: height };
                let _ = UpdateLayeredWindow(
                    window,
                    None,
                    Some(&self.origin),
                    Some(&size),
                    Some(memory),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                SelectObject(memory, previous);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(memory);
            ReleaseDC(None, desktop);
        }
    }
}

/// An open area picker; dropping it removes the overlay.
pub struct Picker {
    choosing: Rc<Choosing>,
}

impl Drop for Picker {
    fn drop(&mut self) {
        // The bar goes with the window that owns it.
        destroy(window_of(&self.choosing.window));
    }
}

impl Picker {
    /// Covers `display`. `done` receives the area in the screen's pixels, or nothing if
    /// cancelled.
    pub fn open(display: &Display, done: impl FnOnce(Option<Area>) + 'static) -> Option<Picker> {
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
        let screen = info.rcMonitor;
        let choosing = Rc::new(Choosing {
            screen: (screen.right - screen.left, screen.bottom - screen.top),
            origin: POINT { x: screen.left, y: screen.top },
            scale: f64::from(dpi.max(96)) / 96.0,
            window: Cell::new(0),
            bar: Cell::new(0),
            from: Cell::default(),
            to: Cell::default(),
            dragging: Cell::new(false),
            chosen: Cell::new(None),
            done: RefCell::new(Some(Box::new(done))),
        });
        let quiet = test_directory().is_some();
        let topmost = if quiet { WINDOW_EX_STYLE::default() } else { WS_EX_TOPMOST };
        let title = format!("{} select area", product().name);
        let state = choosing.clone();
        let window = create_window(
            WindowSpec {
                class: "Blankr.Area",
                title: &title,
                style: WS_POPUP,
                ex_style: topmost | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                frame: screen,
                parent: None,
            },
            Box::new(move |hwnd, message, wparam: WPARAM, lparam| {
                match message {
                    WM_LBUTTONDOWN => {
                        // SAFETY: the pointer belongs to this window while dragging.
                        unsafe { SetCapture(hwnd) };
                        state.begin(point(lparam));
                    }
                    WM_MOUSEMOVE if state.dragging.get() => {
                        state.to.set(point(lparam));
                        state.render();
                    }
                    WM_LBUTTONUP if state.dragging.get() => {
                        state.to.set(point(lparam));
                        state.settle();
                        // SAFETY: gives the pointer back.
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    WM_KEYDOWN if wparam.0 == usize::from(VK_RETURN.0) => state.confirm(),
                    WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => state.finish(None),
                    WM_CLOSE => state.finish(None),
                    WM_SETCURSOR => {
                        // SAFETY: one of Windows' own pointers.
                        unsafe { SetCursor(LoadCursorW(None, IDC_CROSS).ok()) };
                        return Some(LRESULT(1));
                    }
                    _ => return None,
                }
                Some(LRESULT(0))
            }),
        );
        choosing.window.set(window.0 as isize);
        let bar = buttons(window, &choosing, topmost);
        choosing.bar.set(bar.0 as isize);
        leave_out(window, true);
        leave_out(bar, true);
        choosing.render();
        // SAFETY: showing this program's window.
        unsafe {
            if quiet {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(window, SW_SHOW);
                let _ = SetForegroundWindow(window);
            }
        }
        Some(Picker { choosing })
    }

    /// Drags from one corner to another, as a test would with the pointer.
    #[cfg(feature = "test-hooks")]
    pub fn test_drag(&self, from: (i32, i32), to: (i32, i32)) {
        self.choosing.begin(from);
        self.choosing.to.set(to);
        self.choosing.settle();
    }

    #[cfg(feature = "test-hooks")]
    pub fn test_confirm(&self) {
        self.choosing.confirm();
    }
}

/// The Cancel and Record buttons, in a small window of their own above the overlay.
fn buttons(owner: HWND, choosing: &Rc<Choosing>, topmost: WINDOW_EX_STYLE) -> HWND {
    let scale = choosing.scale;
    let px = |v: f64| (v * scale).round() as i32;
    let title = format!("{} area buttons", product().name);
    let bar = create_window(
        WindowSpec {
            class: "Blankr.AreaBar",
            title: &title,
            style: WS_POPUP | WS_CLIPCHILDREN,
            // Clicking leaves the keyboard with the overlay, for Enter and Escape.
            ex_style: topmost | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            frame: RECT::default(),
            parent: Some(owner),
        },
        Box::new(|hwnd, message, wparam, lparam| {
            surface_message(hwnd, message, wparam, lparam, &|canvas| canvas.fill(canvas.bounds(), PLATE))
        }),
    );
    // SAFETY: appearance of this program's window (Windows 11; ignored before).
    unsafe {
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            bar,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corners).cast(),
            size_of_val(&corners) as u32,
        );
    }
    let choice = |name: &'static str, x: f64, primary: bool, action: fn(&Choosing)| {
        // Held weakly: the picker owns the window that holds this button.
        let choosing = Rc::downgrade(choosing);
        let button = Button::new(bar, name, move |canvas, state| {
            canvas.fill(canvas.bounds(), PLATE);
            let radius = 7.0 * scale;
            if primary {
                canvas.round(canvas.bounds(), radius, RED);
            }
            if state.hover || state.pressed {
                let strength = if state.pressed { 0.2 } else { 0.1 };
                canvas.round(canvas.bounds(), radius, alpha(0xFFFFFF, strength));
            }
            let font = Font::semibold(13.0 * scale);
            canvas.text(name, canvas.bounds(), &font, rgb(0xFFFFFF), Align::Center);
        })
        .on_click(move || {
            if let Some(choosing) = choosing.upgrade() {
                action(&choosing);
            }
        });
        button.place(px(x), px(7.0), px(100.0), px(30.0));
    };
    choice(text::CANCEL, 6.0, false, |c| c.finish(None));
    choice(text::RECORD, 110.0, true, Choosing::confirm);
    bar
}
