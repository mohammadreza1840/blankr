//! The line numbers beside the text.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blankr_core::text::{line_of, line_starts_utf16};
use blankr_core::theme::{EDITOR_BG, TERTIARY_TEXT};
use blankr_ui::win::richedit::RichEdit;
use blankr_ui::win::windows::Win32::Foundation::{HWND, RECT};
use blankr_ui::win::{Align, Canvas, Font, Surface, client_size, invalidate, text_width, themed};

#[derive(Default)]
struct State {
    /// Where each line starts; empty until needed again.
    starts: RefCell<Vec<usize>>,
    /// Pixels per design unit, zoom included.
    scale: Cell<f64>,
}

pub struct Gutter {
    pub view: Surface,
    edit: RichEdit,
    state: Rc<State>,
}

fn draw(canvas: &Canvas, edit: RichEdit, state: &State) {
    canvas.fill(canvas.bounds(), themed(EDITOR_BG));
    let starts = state.starts.borrow();
    if starts.is_empty() {
        return;
    }
    let scale = state.scale.get();
    let font = Font::mono(10.5 * scale);
    let color = themed(TERTIARY_TEXT);
    let length = edit.len();
    let first = edit.line_start(edit.first_visible_line()).unwrap_or(0);
    // The height of one displayed row, for centering the number on it.
    let row = |at: usize, top: i32| {
        let below = edit.line_start(edit.line_of(at) + 1).map(|next| edit.position(next).y - top);
        below.filter(|h| *h > 0 && f64::from(*h) < 60.0 * scale).unwrap_or((17.0 * scale) as i32)
    };
    for line in line_of(&starts, first)..starts.len() {
        let start = starts[line];
        if start > length {
            break;
        }
        let top = edit.position(start).y;
        if top > canvas.height {
            break;
        }
        let area = RECT {
            left: 0,
            top,
            right: canvas.width - (8.0 * scale) as i32,
            bottom: top + row(start, top),
        };
        canvas.text(&(line + 1).to_string(), area, &font, color, Align::Right);
    }
}

impl Gutter {
    pub fn new(parent: HWND, edit: RichEdit) -> Gutter {
        let state = Rc::new(State::default());
        let painted = state.clone();
        let view = Surface::new(parent, move |canvas| draw(canvas, edit, &painted), |_, _, _, _| None);
        Gutter { view, edit, state }
    }

    /// Call when the text changes.
    pub fn text_changed(&self) {
        self.state.starts.borrow_mut().clear();
    }

    /// The width needed at this zoom, in pixels. Counts the lines if they changed.
    pub fn width(&self, scale: f64) -> i32 {
        self.state.scale.set(scale);
        self.count();
        let digits = self.state.starts.borrow().len().to_string().len().max(3);
        let digit = text_width("8", &Font::mono(10.5 * scale));
        (digits as f64 * digit + 18.0 * scale).ceil() as i32
    }

    fn count(&self) {
        if self.state.starts.borrow().is_empty() {
            let starts = line_starts_utf16(&self.edit.utf16());
            *self.state.starts.borrow_mut() = starts;
        }
    }

    /// The text moved under an unchanged set of lines.
    pub fn scrolled(&self) {
        invalidate(self.view.hwnd);
    }

    pub fn redraw(&self) {
        if client_size(self.view.hwnd).0 > 0 {
            self.count();
            invalidate(self.view.hwnd);
        }
    }
}
