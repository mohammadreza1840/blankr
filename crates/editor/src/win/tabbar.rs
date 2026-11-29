//! The row of tabs. A single click selects, a double click renames.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blankr_core::theme::{
    ACCENT, CHROME, IDLE_TAB, Rgba, SECONDARY_TEXT, SELECTED_TAB, SEPARATOR, TERTIARY_TEXT, TEXT,
};
use blankr_ui::win::windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HFONT};
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::windows::core::{HSTRING, w};
use blankr_ui::win::{
    Align, Button, ButtonState, Canvas, Font, Surface, after, blend, create_control, destroy, focus, frame_fill, ink,
    invalidate, send, set_colors, set_window_text, show, subclass, text_width, themed, tooltip, window_text,
};

/// What one tab shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TabInfo {
    pub id: String,
    pub title: String,
    /// The user's own name for it, which renaming starts from.
    pub custom_title: Option<String>,
    pub path: Option<String>,
    pub selected: bool,
}

#[derive(Default)]
struct Look {
    title: RefCell<String>,
    selected: Cell<bool>,
    /// Pixels per design unit.
    scale: Cell<f64>,
}

impl Look {
    /// The translucent color that marks a tab.
    fn tint(&self) -> Rgba {
        if self.selected.get() {
            let accent = themed(ACCENT);
            blend(Rgba { a: 0.12, ..accent }, themed(SELECTED_TAB))
        } else {
            themed(IDLE_TAB)
        }
    }

    /// The tint over the bar, as the buttons inside the tab paint it.
    fn background(&self) -> Rgba {
        blend(self.tint(), frame_fill())
    }
}

struct Chip {
    info: TabInfo,
    look: Rc<Look>,
    view: Surface,
    title: Button,
    close: Button,
    field: Cell<Option<HWND>>,
}

struct State {
    chips: RefCell<Vec<Rc<Chip>>>,
    scroll: Cell<i32>,
    /// Width of all chips together.
    content: Cell<i32>,
    scale: Cell<f64>,
    font: Cell<isize>,
}

pub struct TabBar {
    pub view: Surface,
    strip: Surface,
    add: Button,
    state: Rc<State>,
}

fn px(value: f64, scale: f64) -> i32 {
    (value * scale).round() as i32
}

/// A small square button showing a symbol.
fn paint_symbol(canvas: &Canvas, state: ButtonState, background: Rgba, glyph: &str, size: f64, tint: Rgba) {
    canvas.fill(canvas.bounds(), background);
    if state.hover || state.pressed || state.focused {
        let strength = if state.pressed { 0.12 } else { 0.07 };
        canvas.round(canvas.bounds(), size * 0.45, Rgba { a: strength, ..themed(TEXT) });
    }
    canvas.text(glyph, canvas.bounds(), &blankr_ui::win::icon_font(size), ink(tint), Align::Center);
}

impl TabBar {
    pub fn new(parent: HWND) -> TabBar {
        let state = Rc::new(State {
            chips: RefCell::default(),
            scroll: Cell::new(0),
            content: Cell::new(0),
            scale: Cell::new(1.0),
            font: Cell::new(0),
        });
        let view = Surface::new(
            parent,
            |canvas| {
                canvas.fill(canvas.bounds(), frame_fill());
                let mut line = canvas.bounds();
                line.top = line.bottom - 1;
                canvas.fill(line, blend(themed(SEPARATOR), frame_fill()));
            },
            |_, _, _, _| None,
        );
        let wheel = state.clone();
        let strip = Surface::new(
            view.hwnd,
            |canvas| canvas.fill(canvas.bounds(), frame_fill()),
            move |hwnd, message, wparam: WPARAM, _: LPARAM| {
                if message != WM_MOUSEWHEEL && message != 0x020E {
                    return None;
                }
                // Sideways wheels report the opposite sign.
                let turned = f64::from((wparam.0 >> 16) as i16) * if message == WM_MOUSEWHEEL { -1.0 } else { 1.0 };
                wheel.scroll.set(wheel.scroll.get() + (turned / 2.0 * wheel.scale.get()) as i32);
                place(&wheel, hwnd);
                Some(LRESULT(0))
            },
        );
        let add = Button::new(view.hwnd, "New tab", {
            let state = state.clone();
            move |canvas, button| {
                let scale = state.scale.get();
                paint_symbol(canvas, button, frame_fill(), "\u{E710}", 12.0 * scale, themed(SECONDARY_TEXT));
            }
        })
        .on_click(|| {
            super::with(|app| app.new_tab());
        });
        tooltip(add.hwnd, "New tab (Ctrl+T)");
        TabBar { view, strip, add, state }
    }

    pub fn height(scale: f64) -> f64 {
        42.0 * scale
    }

    /// Redraws the tabs when anything about them changed.
    pub fn show(&self, tabs: Vec<TabInfo>, scale: f64) {
        let same_tabs = self.state.scale.get() == scale && {
            let chips = self.state.chips.borrow();
            chips.len() == tabs.len() && chips.iter().zip(&tabs).all(|(c, t)| c.info.id == t.id)
        };
        let selected = |chips: &[Rc<Chip>]| chips.iter().find(|c| c.look.selected.get()).map(|c| c.info.id.clone());
        let before = selected(&self.state.chips.borrow());
        self.state.scale.set(scale);
        if same_tabs {
            // Restyled in place, so a double click lands on the same button.
            let chips = self.state.chips.borrow().clone();
            let updated: Vec<Rc<Chip>> = chips
                .iter()
                .zip(tabs)
                .map(|(chip, info)| {
                    *chip.look.title.borrow_mut() = info.title.clone();
                    chip.look.selected.set(info.selected);
                    set_window_text(chip.title.hwnd, &format!("Tab {}", info.title));
                    tooltip(chip.title.hwnd, info.path.as_deref().unwrap_or(""));
                    Rc::new(Chip {
                        info,
                        look: chip.look.clone(),
                        view: chip.view,
                        title: chip.title,
                        close: chip.close,
                        field: Cell::new(chip.field.get()),
                    })
                })
                .collect();
            *self.state.chips.borrow_mut() = updated;
        } else {
            let old: Vec<Rc<Chip>> = self.state.chips.borrow_mut().drain(..).collect();
            for chip in old {
                destroy(chip.view.hwnd);
            }
            let chips = tabs.into_iter().map(|info| self.chip(info, scale)).collect();
            *self.state.chips.borrow_mut() = chips;
        }
        self.layout();
        if selected(&self.state.chips.borrow()) != before {
            self.reveal_selected();
        }
    }

    fn chip(&self, info: TabInfo, scale: f64) -> Rc<Chip> {
        let look = Rc::new(Look::default());
        *look.title.borrow_mut() = info.title.clone();
        look.selected.set(info.selected);
        look.scale.set(scale);

        let painted = look.clone();
        let id = info.id.clone();
        let view = Surface::new(
            self.strip.hwnd,
            move |canvas| {
                let scale = painted.scale.get();
                // The tab's tint is laid over the bar once; `background` includes both.
                canvas.fill(canvas.bounds(), frame_fill());
                canvas.round(canvas.bounds(), 5.0 * scale, painted.tint());
                if painted.selected.get() {
                    let line = blend(themed(SEPARATOR), frame_fill());
                    canvas.outline(canvas.bounds(), 5.0 * scale, line, 1.0);
                }
            },
            move |_, message, wparam: WPARAM, _| {
                // Typing in the rename field.
                if message == WM_COMMAND && (wparam.0 >> 16) as u32 == EN_CHANGE {
                    super::with(|app| app.rename_changed(&id));
                    return Some(LRESULT(0));
                }
                None
            },
        );

        let painted = look.clone();
        let title = Button::new(view.hwnd, &format!("Tab {}", info.title), move |canvas, _| {
            let scale = painted.scale.get();
            let selected = painted.selected.get();
            canvas.fill(canvas.bounds(), painted.background());
            let font = if selected { Font::semibold(12.0 * scale) } else { Font::ui(12.0 * scale) };
            let color = themed(if selected { TEXT } else { SECONDARY_TEXT });
            canvas.text(&painted.title.borrow(), canvas.bounds(), &font, ink(color), Align::Left);
        });
        let (one, two) = (info.id.clone(), info.id.clone());
        let title = title
            .on_click(move || {
                super::with(|app| app.tab_clicked(&one, false));
            })
            .on_double_click(move || {
                super::with(|app| app.tab_clicked(&two, true));
            });
        tooltip(title.hwnd, info.path.as_deref().unwrap_or(""));

        let painted = look.clone();
        let id = info.id.clone();
        let close = Button::new(view.hwnd, "Close tab", move |canvas, button| {
            let scale = painted.scale.get();
            paint_symbol(canvas, button, painted.background(), "\u{E711}", 9.0 * scale, themed(TERTIARY_TEXT));
        })
        .on_click(move || {
            let id = id.clone();
            // Closing destroys this button, so it happens after the click is over.
            after(0.0, move || {
                super::with(|app| app.close_tab(&id));
            });
        });
        tooltip(close.hwnd, "Close tab");
        Rc::new(Chip { info, look, view, title, close, field: Cell::new(None) })
    }

    pub fn layout(&self) {
        let scale = self.state.scale.get();
        let (width, height) = blankr_ui::win::client_size(self.view.hwnd);
        let add = px(28.0, scale);
        let strip = (width - add - px(10.0, scale)).max(0);
        blankr_ui::win::move_window(self.strip.hwnd, 0, 0, strip, (height - 1).max(0));
        self.add.place(strip, (height - add) / 2, add, add);
        place(&self.state, self.strip.hwnd);
        invalidate(self.view.hwnd);
        invalidate(self.add.hwnd);
    }

    /// Keeps the selected tab in view when there are more tabs than fit.
    pub fn reveal_selected(&self) {
        let scale = self.state.scale.get();
        let (width, _) = blankr_ui::win::client_size(self.strip.hwnd);
        if width == 0 {
            return;
        }
        let margin = px(10.0, scale);
        let mut x = margin;
        let gap = px(4.0, scale);
        for chip in self.state.chips.borrow().iter() {
            let chip_width = width_of(chip, scale);
            if chip.look.selected.get() {
                let scroll = self.state.scroll.get();
                if x - margin < scroll {
                    self.state.scroll.set(x - margin);
                } else if x + chip_width + margin > scroll + width {
                    self.state.scroll.set(x + chip_width + margin - width);
                }
            }
            x += chip_width + gap;
        }
        place(&self.state, self.strip.hwnd);
    }

    /// Replaces a tab's title with a text field.
    pub fn begin_rename(&self, id: &str) {
        let chip = self.state.chips.borrow().iter().find(|c| c.info.id == id).cloned();
        let Some(chip) = chip else { return };
        let scale = self.state.scale.get();
        let style = ES_AUTOHSCROLL as u32 | WS_VISIBLE.0;
        // Its own layer, so Windows draws its text solidly over glass.
        let field = create_control(w!("EDIT"), "", style, WS_EX_LAYERED, chip.view.hwnd);
        // SAFETY: a fully opaque layered child of this program.
        unsafe {
            let _ = SetLayeredWindowAttributes(field, COLORREF(0), 255, LWA_ALPHA);
        }
        // SAFETY: a font owned by the tab bar until the next rename.
        unsafe {
            let old = self.state.font.get();
            if old != 0 {
                let _ = DeleteObject(HFONT(old as *mut _).into());
            }
            let font = CreateFontW(
                -px(12.0, scale),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                0,
                &HSTRING::from("Segoe UI"),
            );
            self.state.font.set(font.0 as isize);
            send(field, WM_SETFONT, font.0 as usize, 1);
        }
        let solid = blend(chip.look.tint(), themed(CHROME));
        set_colors(field, themed(TEXT), solid);
        let hint = HSTRING::from("Untitled");
        // EM_SETCUEBANNER: grey text shown while empty.
        send(field, 0x1501, 1, hint.as_ptr() as isize);
        set_window_text(field, chip.info.custom_title.as_deref().unwrap_or(""));
        subclass(
            field,
            Box::new(|_, message, wparam: WPARAM, _| {
                let key = wparam.0 as u32;
                let done = match message {
                    WM_KEYDOWN => key == u32::from(VK_RETURN.0) || key == u32::from(VK_ESCAPE.0),
                    WM_KILLFOCUS => true,
                    // The Enter and Escape characters would only beep.
                    WM_CHAR if key == 13 || key == 27 => return Some(LRESULT(0)),
                    _ => false,
                };
                if done {
                    after(0.0, || {
                        super::with(|app| app.finish_rename());
                    });
                }
                None
            }),
        );
        show(chip.title.hwnd, false);
        chip.field.set(Some(field));
        self.layout();
        focus(field);
        send(field, 0x00B1, 0, -1); // EM_SETSEL: everything.
    }

    /// The text being typed as a tab's new name.
    pub fn draft(&self, id: &str) -> Option<String> {
        let chip = self.state.chips.borrow().iter().find(|c| c.info.id == id).cloned()?;
        let field = chip.field.get()?;
        let text = window_text(field);
        *chip.look.title.borrow_mut() = text.clone();
        self.layout();
        Some(text)
    }

    /// Removes the rename field.
    pub fn end_rename(&self) {
        let chips = self.state.chips.borrow().clone();
        for chip in chips {
            if let Some(field) = chip.field.take() {
                blankr_ui::win::forget(field);
                destroy(field);
                show(chip.title.hwnd, true);
            }
        }
    }

    pub fn theme_changed(&self) {
        blankr_ui::win::redraw_all(self.view.hwnd);
    }
}

fn width_of(chip: &Chip, scale: f64) -> i32 {
    let selected = chip.look.selected.get();
    let font = if selected { Font::semibold(12.0 * scale) } else { Font::ui(12.0 * scale) };
    let measured = text_width(&chip.look.title.borrow(), &font) + 2.0 * scale;
    let minimum = if chip.field.get().is_some() { 64.0 } else { 48.0 };
    let title = measured.clamp(minimum * scale, 160.0 * scale);
    title.round() as i32 + px(8.0 + 2.0 + 16.0 + 8.0, scale)
}

/// Positions the chips inside the strip at the current scroll offset.
fn place(state: &State, strip: HWND) {
    let scale = state.scale.get();
    let (width, _) = blankr_ui::win::client_size(strip);
    let chips = state.chips.borrow().clone();
    let widths: Vec<i32> = chips.iter().map(|c| width_of(c, scale)).collect();
    let margin = px(10.0, scale);
    let gap = px(4.0, scale);
    let content = widths.iter().sum::<i32>() + gap * (widths.len() as i32 - 1).max(0) + 2 * margin;
    state.content.set(content);
    state.scroll.set(state.scroll.get().clamp(0, (content - width).max(0)));
    let mut x = margin - state.scroll.get();
    for (chip, chip_width) in chips.iter().zip(widths) {
        let height = px(30.0, scale);
        blankr_ui::win::move_window(chip.view.hwnd, x, px(6.0, scale), chip_width, height);
        let title = chip_width - px(8.0 + 2.0 + 16.0 + 8.0, scale);
        let inset = px(3.0, scale);
        chip.title.place(px(8.0, scale), inset, title, height - 2 * inset);
        if let Some(field) = chip.field.get() {
            let line = px(17.0, scale);
            blankr_ui::win::move_window(field, px(8.0, scale), (height - line) / 2, title, line);
        }
        chip.close.place(px(10.0, scale) + title, px(7.0, scale), px(16.0, scale), px(16.0, scale));
        for window in [chip.view.hwnd, chip.title.hwnd, chip.close.hwnd] {
            invalidate(window);
        }
        x += chip_width + gap;
    }
    invalidate(strip);
}
