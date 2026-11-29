//! The status bar under Markdown and code, and the badge that shows a new zoom level.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blankr_core::theme::{EDITOR_BG, SECONDARY_TEXT, SEPARATOR, TEXT};
use blankr_ui::win::windows::Win32::Foundation::{HWND, RECT};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos};
use blankr_ui::win::{
    Align, Debounce, Font, Layer, Surface, blend, ink, invalidate, set_layer, show, text_width, themed, tooltip,
    window_fill,
};

#[derive(Default)]
struct Status {
    left: RefCell<String>,
    right: RefCell<String>,
    scale: Cell<f64>,
}

pub struct StatusBar {
    pub view: Surface,
    state: Rc<Status>,
}

impl StatusBar {
    pub fn new(parent: HWND) -> StatusBar {
        let state = Rc::new(Status::default());
        let painted = state.clone();
        let view = Surface::new(
            parent,
            move |canvas| {
                canvas.fill(canvas.bounds(), window_fill());
                canvas.fill(RECT { bottom: 1, ..canvas.bounds() }, themed(SEPARATOR));
                let scale = painted.scale.get();
                let font = Font::ui(10.5 * scale);
                let padding = (12.0 * scale) as i32;
                let area = RECT { left: padding, right: canvas.width - padding, ..canvas.bounds() };
                let right = painted.right.borrow();
                let taken = text_width(&right, &font) as i32 + (6.0 * scale) as i32;
                let color = ink(themed(SECONDARY_TEXT));
                canvas.text(
                    &painted.left.borrow(),
                    RECT { right: area.right - taken, ..area },
                    &font,
                    color,
                    Align::Left,
                );
                canvas.text(&right, area, &font, color, Align::Right);
            },
            |_, _, _, _| None,
        );
        StatusBar { view, state }
    }

    pub fn height(scale: f64) -> f64 {
        22.0 * scale
    }

    pub fn show(&self, left: &str, right: &str, path: Option<&str>, scale: f64) {
        self.state.scale.set(scale);
        *self.state.left.borrow_mut() = left.to_owned();
        *self.state.right.borrow_mut() = right.to_owned();
        tooltip(self.view.hwnd, path.unwrap_or(""));
        invalidate(self.view.hwnd);
    }
}

pub struct ZoomBadge {
    view: Surface,
    text: Rc<RefCell<String>>,
    scale: Rc<Cell<f64>>,
    hide: Debounce,
}

impl ZoomBadge {
    pub fn new(parent: HWND) -> ZoomBadge {
        let text = Rc::new(RefCell::new(String::new()));
        let scale = Rc::new(Cell::new(1.0));
        let (painted, sized) = (text.clone(), scale.clone());
        let view = Surface::new(
            parent,
            move |canvas| {
                let background = blend(themed(SEPARATOR), themed(EDITOR_BG));
                canvas.fill(canvas.bounds(), background);
                let font = Font::semibold(12.0 * sized.get());
                canvas.text(&painted.borrow(), canvas.bounds(), &font, ink(themed(TEXT)), Align::Center);
            },
            |_, _, _, _| None,
        );
        // On glass the text under it has a layer of its own; the badge needs one to be
        // drawn above that.
        set_layer(view.hwnd, Layer::Solid);
        show(view.hwnd, false);
        ZoomBadge { view, text, scale, hide: Debounce::default() }
    }

    /// Shows `percent`, centered `top` pixels below the top of a `width`-wide parent.
    pub fn flash(&self, percent: i32, scale: f64, width: i32, top: i32) {
        *self.text.borrow_mut() = format!("{percent}%");
        self.scale.set(scale);
        let font = Font::semibold(12.0 * scale);
        let w = (text_width(&self.text.borrow(), &font) + 24.0 * scale).ceil() as i32;
        let h = (28.0 * scale).ceil() as i32;
        // SAFETY: the window takes ownership of the region.
        unsafe {
            let shape = CreateRoundRectRgn(0, 0, w + 1, h + 1, h, h);
            SetWindowRgn(self.view.hwnd, Some(shape), true);
            let _ = SetWindowPos(
                self.view.hwnd,
                Some(HWND_TOP),
                (width - w) / 2,
                top,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        invalidate(self.view.hwnd);
        let view = self.view.hwnd;
        self.hide.schedule(1.1, move || show(view, false));
    }
}
