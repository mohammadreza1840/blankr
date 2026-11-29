//! Pieces the panel's pages share: wrapped text, tick boxes, switches, buttons, and a
//! scrolling page that is rebuilt whenever something on it changes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use blankr_core::theme::{ACCENT, CHROME, IDLE_TAB, Rgba, SELECTED_TAB, SEPARATOR, TERTIARY_TEXT, TEXT, rgb};
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK,
    DrawTextW, GetDC, HFONT, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject,
};
use blankr_ui::win::windows::Win32::UI::Controls::{NMHDR, SetScrollInfo};
use blankr_ui::win::windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::windows::core::{HSTRING, w};
use blankr_ui::win::{
    Align, Button, ButtonState, Canvas, Font, Surface, blend, client_size, create_control, destroy, focus, focused,
    forget, icon_font, move_window, redraw_all, send, set_colors, set_window_text, show, style_scrollbars,
    text_width, themed, window_rect,
};

thread_local! {
    static FONTS: RefCell<HashMap<(i32, i32), isize>> = RefCell::new(HashMap::new());
}

/// A text font for Windows' own controls, kept for the life of the program.
pub fn gdi_font(pixels: f64, weight: i32) -> HFONT {
    let height = pixels.round() as i32;
    FONTS.with(|fonts| {
        HFONT(*fonts.borrow_mut().entry((height, weight)).or_insert_with(|| {
            // SAFETY: a standard font.
            let font = unsafe {
                CreateFontW(
                    -height,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    &HSTRING::from("Segoe UI"),
                )
            };
            font.0 as isize
        }) as *mut _)
    })
}

pub fn set_font(control: HWND, pixels: f64, weight: i32) {
    send(control, WM_SETFONT, gdi_font(pixels, weight).0 as usize, 1);
}

/// How tall a control's text is when wrapped to `width` pixels.
fn wrapped_height(text: &str, font: HFONT, width: i32) -> i32 {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut area = RECT { right: width, ..Default::default() };
    // SAFETY: measuring on the screen's device context, which is released again.
    unsafe {
        let dc = GetDC(None);
        let previous = SelectObject(dc, font.into());
        DrawTextW(dc, &mut units, &mut area, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, previous);
        ReleaseDC(None, dc);
    }
    area.bottom
}

/// How a piece of text looks, in design units until it is placed.
#[derive(Clone, Copy)]
pub struct Style {
    pub size: f64,
    pub weight: i32,
    pub color: Rgba,
    pub background: Rgba,
}

impl Style {
    pub fn new(size: f64, color: Rgba, background: Rgba) -> Style {
        Style { size, weight: 400, color, background }
    }

    pub fn semibold(self) -> Style {
        Style { weight: 600, ..self }
    }
}

/// Plain text that screen readers can read; it wraps to its width.
pub fn text(parent: HWND, content: &str, style: Style) -> HWND {
    let Style { size: pixels, weight, color, background } = style;
    // SS_NOPREFIX: "&" is just a character.
    let control = create_control(w!("STATIC"), content, 0x0080 | WS_VISIBLE.0, WINDOW_EX_STYLE::default(), parent);
    set_font(control, pixels, weight);
    set_colors(control, blend(color, background), background);
    control
}

fn focus_ring(canvas: &Canvas, state: ButtonState, radius: f64, scale: f64) {
    if state.focused {
        canvas.outline(canvas.bounds(), radius, themed(ACCENT), scale.max(1.0));
    }
}

/// How a button with a text label looks.
pub struct Label<'a> {
    pub text: &'a str,
    pub font: Font,
    pub color: Rgba,
    /// Prominent buttons have a filled background.
    pub prominent: bool,
    pub scale: f64,
}

pub fn paint_label(canvas: &Canvas, state: ButtonState, background: Rgba, label: Label) {
    let Label { text, font, color, prominent, scale } = label;
    canvas.fill(canvas.bounds(), background);
    let radius = 5.0 * scale;
    if prominent {
        canvas.round(canvas.bounds(), radius, blend(themed(SELECTED_TAB), background));
        canvas.outline(canvas.bounds(), radius, blend(themed(SEPARATOR), background), 1.0);
    }
    if state.hover || state.pressed {
        let strength = if state.pressed { 0.12 } else { 0.06 };
        canvas.round(canvas.bounds(), radius, Rgba { a: strength, ..themed(TEXT) });
    }
    canvas.text(text, canvas.bounds(), &font, blend(color, background), Align::Center);
    focus_ring(canvas, state, radius, scale);
}

/// A small button showing one symbol.
pub fn symbol_button(
    parent: HWND,
    name: &str,
    glyph: &'static str,
    size: f64,
    scale: Rc<Cell<f64>>,
    background: impl Fn() -> Rgba + 'static,
) -> Button {
    Button::new(parent, name, move |canvas, state| {
        let scale = scale.get();
        let under = background();
        canvas.fill(canvas.bounds(), under);
        if state.hover || state.pressed {
            let strength = if state.pressed { 0.12 } else { 0.07 };
            canvas.round(canvas.bounds(), 5.0 * scale, Rgba { a: strength, ..themed(TEXT) });
        }
        let mut tint = blend(themed(blankr_core::theme::SECONDARY_TEXT), under);
        if state.disabled {
            tint = Rgba { a: 0.35, ..tint };
        }
        canvas.text(glyph, canvas.bounds(), &icon_font(size * scale), tint, Align::Center);
        focus_ring(canvas, state, 5.0 * scale, scale);
    })
}

type Action = Rc<dyn Fn()>;
type Slider = (isize, Rc<dyn Fn(i32)>);
type Edited = (isize, Action);
type Sliders = Rc<RefCell<Vec<Slider>>>;
type Edits = Rc<RefCell<Vec<Edited>>>;

#[derive(Default)]
struct Content {
    view: Option<Surface>,
    controls: Vec<HWND>,
}

#[derive(Default)]
struct Scroll {
    content: Cell<isize>,
    height: Cell<i32>,
    offset: Cell<i32>,
}

/// A page that scrolls when its contents are taller than the panel.
pub struct ScrollPage {
    pub view: Surface,
    content: RefCell<Content>,
    scroll: Rc<Scroll>,
}

fn place(view: HWND, scroll: &Scroll) {
    let (width, height) = client_size(view);
    let most = (scroll.height.get() - height).max(0);
    scroll.offset.set(scroll.offset.get().clamp(0, most));
    let info = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: (scroll.height.get() - 1).max(0),
        nPage: height.max(0) as u32,
        nPos: scroll.offset.get(),
        ..Default::default()
    };
    // SAFETY: setting this window's own scroll bar.
    unsafe {
        SetScrollInfo(view, SB_VERT, &info, true);
    }
    let content = HWND(scroll.content.get() as *mut _);
    if !content.is_invalid() {
        move_window(content, 0, -scroll.offset.get(), width, scroll.height.get().max(height));
    }
}

fn scroll_message(view: HWND, scroll: &Scroll, message: u32, wparam: WPARAM) -> Option<LRESULT> {
    let page = client_size(view).1;
    let to = match message {
        WM_MOUSEWHEEL => scroll.offset.get() - i32::from((wparam.0 >> 16) as i16) / 2,
        WM_VSCROLL => match SCROLLBAR_COMMAND((wparam.0 & 0xFFFF) as i32) {
            SB_LINEUP => scroll.offset.get() - 30,
            SB_LINEDOWN => scroll.offset.get() + 30,
            SB_PAGEUP => scroll.offset.get() - page,
            SB_PAGEDOWN => scroll.offset.get() + page,
            SB_THUMBTRACK | SB_THUMBPOSITION => {
                let mut info =
                    SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_TRACKPOS, ..Default::default() };
                // SAFETY: reading this window's own scroll bar.
                unsafe {
                    let _ = GetScrollInfo(view, SB_VERT, &mut info);
                }
                info.nTrackPos
            }
            _ => return Some(LRESULT(0)),
        },
        _ => return None,
    };
    scroll.offset.set(to);
    place(view, scroll);
    Some(LRESULT(0))
}

impl ScrollPage {
    pub fn new(parent: HWND) -> ScrollPage {
        let scroll = Rc::new(Scroll::default());
        let seen = scroll.clone();
        let view = Surface::new(
            parent,
            |canvas| canvas.fill(canvas.bounds(), themed(CHROME)),
            move |hwnd, message, wparam, _| scroll_message(hwnd, &seen, message, wparam),
        );
        // SAFETY: giving this page a vertical scroll bar.
        unsafe {
            let style = GetWindowLongPtrW(view.hwnd, GWL_STYLE);
            SetWindowLongPtrW(view.hwnd, GWL_STYLE, style | WS_VSCROLL.0 as isize);
        }
        ScrollPage { view, content: RefCell::default(), scroll }
    }

    pub fn layout(&self) {
        place(self.view.hwnd, &self.scroll);
    }

    /// Replaces the page's contents with what `fill` lays out.
    pub fn build(&self, scale: f64, fill: impl Fn(&mut Column)) {
        let outer = window_rect(self.view.hwnd);
        let mut width = outer.right - outer.left;
        let height = outer.bottom - outer.top;
        let mut column = self.column(scale, width);
        fill(&mut column);
        if column.height() > height {
            // It will scroll, so lay it out again beside the scroll bar.
            // SAFETY: queries about this window's display.
            width -= unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(self.view.hwnd)) };
            discard(column.view, &column.controls);
            column = self.column(scale, width);
            fill(&mut column);
        }
        self.replace(column);
    }

    fn column(&self, scale: f64, width: i32) -> Column {
        let cards: Rc<RefCell<Vec<RECT>>> = Rc::default();
        let sliders: Sliders = Rc::default();
        let edits: Edits = Rc::default();
        let (painted, slid, edited) = (cards.clone(), sliders.clone(), edits.clone());
        let view = Surface::new(
            self.view.hwnd,
            move |canvas| {
                let chrome = themed(CHROME);
                canvas.fill(canvas.bounds(), chrome);
                for card in painted.borrow().iter() {
                    canvas.round(*card, 8.0 * scale, blend(themed(IDLE_TAB), chrome));
                }
            },
            move |_, message, wparam: WPARAM, lparam: LPARAM| {
                let slider = |control: isize| {
                    slid.borrow().iter().find(|(c, _)| *c == control).map(|(_, a)| a.clone())
                };
                match message {
                    WM_HSCROLL => slider(lparam.0).map(|action| {
                        // TBM_GETPOS
                        action(send(HWND(lparam.0 as *mut _), WM_USER, 0, 0) as i32);
                        LRESULT(0)
                    }),
                    WM_NOTIFY => {
                        // SAFETY: every notification starts with this header.
                        let from = unsafe { (*(lparam.0 as *const NMHDR)).hwndFrom };
                        slider(from.0 as isize).and_then(|_| super::slider::draw(lparam, scale))
                    }
                    WM_COMMAND if (wparam.0 >> 16) as u32 == EN_CHANGE => {
                        let found =
                            edited.borrow().iter().find(|(c, _)| *c == lparam.0).map(|(_, a)| a.clone());
                        found.map(|action| {
                            action();
                            LRESULT(0)
                        })
                    }
                    _ => None,
                }
            },
        );
        show(view.hwnd, false);
        Column { view, scale, width, y: 0.0, cards, sliders, edits, controls: Vec::new() }
    }

    fn replace(&self, column: Column) {
        let height = column.height();
        let new = Content { view: Some(column.view), controls: column.controls };
        let old = self.content.replace(new);
        // A keyboard user stays on the same control.
        let focused = focused();
        let place_of_focus = old.controls.iter().position(|&c| c == focused);
        self.scroll.content.set(column.view.hwnd.0 as isize);
        self.scroll.height.set(height);
        place(self.view.hwnd, &self.scroll);
        show(column.view.hwnd, true);
        let again = place_of_focus.and_then(|at| self.content.borrow().controls.get(at).copied());
        if let Some(control) = again {
            focus(control);
        }
        if let Some(view) = old.view {
            discard(view, &old.controls);
        }
        style_scrollbars(self.view.hwnd);
        redraw_all(self.view.hwnd);
    }
}

fn discard(view: Surface, controls: &[HWND]) {
    controls.iter().for_each(|&c| forget(c));
    destroy(view.hwnd);
}

/// What a tick box shows.
pub struct Tick<'a> {
    pub title: &'a str,
    pub on: bool,
    pub size: f64,
    pub background: fn() -> Rgba,
}

/// What a button that opens a list of choices shows.
pub struct Dropdown<'a> {
    pub name: &'a str,
    pub choices: Vec<&'static str>,
    pub selected: usize,
    pub background: fn() -> Rgba,
}

/// Lays controls out from top to bottom, in design units.
pub struct Column {
    pub view: Surface,
    pub scale: f64,
    /// The page's width in pixels.
    width: i32,
    pub y: f64,
    /// Rounded areas painted behind controls.
    cards: Rc<RefCell<Vec<RECT>>>,
    sliders: Sliders,
    edits: Edits,
    controls: Vec<HWND>,
}

impl Column {
    pub fn px(&self, value: f64) -> i32 {
        (value * self.scale).round() as i32
    }

    /// How tall everything laid out so far is, in pixels.
    fn height(&self) -> i32 {
        (self.y * self.scale).ceil() as i32
    }

    /// The page's width in design units.
    pub fn width(&self) -> f64 {
        f64::from(self.width) / self.scale
    }

    pub fn place(&mut self, control: HWND, x: f64, y: f64, width: f64, height: f64) {
        move_window(control, self.px(x), self.px(y), self.px(width), self.px(height));
        self.controls.push(control);
    }

    /// Wrapped text at a position; returns its height in design units.
    pub fn text_at(&mut self, content: &str, x: f64, y: f64, width: f64, style: Style) -> (HWND, f64) {
        let style = Style { size: style.size * self.scale, ..style };
        let control = text(self.view.hwnd, content, style);
        let font = gdi_font(style.size, style.weight);
        let height = f64::from(wrapped_height(content, font, self.px(width))) / self.scale;
        self.place(control, x, y, width, height + 1.0);
        (control, height)
    }

    /// A rounded background from `top` to the current position.
    pub fn card(&mut self, x: f64, top: f64, width: f64) {
        let area = RECT { left: self.px(x), top: self.px(top), right: self.px(x + width), bottom: self.px(self.y) };
        self.cards.borrow_mut().push(area);
    }

    /// A tick box with its title.
    pub fn checkbox(&mut self, tick: Tick, x: f64, width: f64, action: impl Fn(bool) + 'static) {
        let scale = self.scale;
        let Tick { title, on, size, background } = tick;
        let name = format!("{title}, {}", if on { "checked" } else { "not checked" });
        let label = title.to_owned();
        let button = Button::new(self.view.hwnd, &name, move |canvas, state| {
            let under = background();
            canvas.fill(canvas.bounds(), under);
            let side = (14.0 * scale).round() as i32;
            let top = (canvas.height - side) / 2;
            let square = RECT { left: 1, top, right: 1 + side, bottom: top + side };
            if on {
                canvas.round(square, 3.0 * scale, themed(ACCENT));
                canvas.text("\u{E73E}", square, &icon_font(10.0 * scale), rgb(0xFFFFFF), Align::Center);
            } else {
                let line = blend(themed(TERTIARY_TEXT), under);
                canvas.outline(square, 3.0 * scale, line, scale.max(1.0));
            }
            if state.hover {
                canvas.round(square, 3.0 * scale, Rgba { a: 0.08, ..themed(TEXT) });
            }
            let area = RECT { left: square.right + (7.0 * scale) as i32, ..canvas.bounds() };
            canvas.text(&label, area, &Font::ui(size * scale), blend(themed(TEXT), under), Align::Left);
            focus_ring(canvas, state, 4.0 * scale, scale);
        })
        .on_click(move || action(!on));
        self.place(button.hwnd, x, self.y, width, 20.0);
    }

    /// An on/off switch with its right edge at `right`.
    pub fn switch(
        &mut self,
        name: &str,
        on: bool,
        right: f64,
        middle: f64,
        background: impl Fn() -> Rgba + 'static,
        action: impl Fn(bool) + 'static,
    ) {
        let scale = self.scale;
        let name = format!("{name}, {}", if on { "on" } else { "off" });
        let button = Button::new(self.view.hwnd, &name, move |canvas, state| {
            let under = background();
            canvas.fill(canvas.bounds(), under);
            let radius = f64::from(canvas.height) / 2.0;
            let track = if on { themed(ACCENT) } else { blend(Rgba { a: 0.28, ..themed(TEXT) }, under) };
            canvas.round(canvas.bounds(), radius, track);
            let inset = (2.0 * scale).round() as i32;
            let knob = canvas.height - 2 * inset;
            let left = if on { canvas.width - inset - knob } else { inset };
            let area = RECT { left, top: inset, right: left + knob, bottom: inset + knob };
            canvas.round(area, f64::from(knob) / 2.0, rgb(0xFFFFFF));
            focus_ring(canvas, state, radius, scale);
        })
        .on_click(move || action(!on));
        self.place(button.hwnd, right - 34.0, middle - 9.0, 34.0, 18.0);
    }

    /// A button with a label, as wide as its text; returns that width.
    pub fn button(
        &mut self,
        title: &str,
        x: f64,
        background: impl Fn() -> Rgba + 'static,
        action: impl Fn() + 'static,
    ) -> f64 {
        let scale = self.scale;
        let width = text_width(title, &Font::ui(12.0 * scale)) / scale + 22.0;
        let label = title.to_owned();
        let button = Button::new(self.view.hwnd, title, move |canvas, state| {
            let font = Font::ui(12.0 * scale);
            let label = Label { text: &label, font, color: themed(TEXT), prominent: true, scale };
            paint_label(canvas, state, background(), label);
        })
        .on_click(action);
        self.place(button.hwnd, x, self.y, width, 24.0);
        width
    }

    /// A button showing the current choice, which opens a menu of the others.
    pub fn dropdown(&mut self, menu: Dropdown, x: f64, width: f64, action: impl Fn(usize) + 'static) {
        let scale = self.scale;
        let Dropdown { name, choices, selected, background } = menu;
        let current = choices.get(selected).copied().unwrap_or("");
        let button = Button::new(self.view.hwnd, &format!("{name}: {current}"), move |canvas, state| {
            let under = background();
            let font = Font::ui(12.0 * scale);
            let empty = Label { text: "", font, color: themed(TEXT), prominent: true, scale };
            paint_label(canvas, state, under, empty);
            let pad = (10.0 * scale) as i32;
            let area = RECT { left: pad, right: canvas.width - 3 * pad, ..canvas.bounds() };
            canvas.text(current, area, &Font::ui(12.0 * scale), themed(TEXT), Align::Left);
            let arrow = RECT { left: canvas.width - 3 * pad, ..canvas.bounds() };
            let tint = blend(themed(TERTIARY_TEXT), under);
            canvas.text("\u{E70D}", arrow, &icon_font(9.0 * scale), tint, Align::Center);
        });
        let hwnd = button.hwnd;
        let action = Rc::new(action);
        button.on_click(move || {
            let items: Vec<blankr_ui::win::MenuItem> = choices
                .iter()
                .enumerate()
                .map(|(i, title)| blankr_ui::win::MenuItem::Command {
                    id: i as u32 + 1,
                    title,
                    checked: i == selected,
                    enabled: true,
                })
                .collect();
            let area = blankr_ui::win::window_rect(hwnd);
            let at = blankr_ui::win::windows::Win32::Foundation::POINT { x: area.left, y: area.bottom };
            if let Some(chosen) = blankr_ui::win::popup_menu(hwnd, at, &items) {
                action(chosen as usize - 1);
            }
        });
        self.place(hwnd, x, self.y, width, 24.0);
    }

    /// A 0 to 100 slider.
    pub fn slider(&mut self, name: &str, value: u8, x: f64, width: f64, action: impl Fn(i32) + 'static) {
        let control = super::slider::create(self.view.hwnd, name, value, themed(CHROME));
        self.sliders.borrow_mut().push((control.0 as isize, Rc::new(action)));
        self.place(control, x, self.y, width, 24.0);
    }

    /// Calls `action` whenever the text of this edit box changes.
    pub fn watch(&mut self, edit: HWND, action: impl Fn() + 'static) {
        self.edits.borrow_mut().push((edit.0 as isize, Rc::new(action)));
    }
}

/// Changes a label made with [`text`].
pub fn set_text(control: HWND, content: &str) {
    set_window_text(control, content);
}
