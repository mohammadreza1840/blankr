//! The tool strip on the right: note tools or viewer tools, with the panel shortcut, the
//! theme and the info button pinned to the bottom. Tools that don't fit above them scroll.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blankr_core::DocumentKind;
use blankr_core::theme::{ACCENT, Rgba, SECONDARY_TEXT, SEPARATOR, TERTIARY_TEXT, TEXT, rgb};
use blankr_core::zoom::{READING_RANGE, Zoom};
use blankr_ui::win::richedit::Format;
use blankr_ui::win::windows::Win32::Foundation::{HWND, LRESULT, POINT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::WM_MOUSEWHEEL;
use blankr_ui::win::{
    Align, Button, ButtonState, Canvas, Font, Surface, client_size, destroy, icon_font, ink, invalidate, move_window,
    redraw_all, set_window_text, themed, tooltip, window_fill, window_rect,
};

/// A command a tool button runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    Attach,
    Bold,
    Italic,
    Underline,
    Larger,
    Smaller,
    MoreSpacing,
    LessSpacing,
    AlignLeft,
    AlignCenter,
    AlignRight,
    Checklist,
    NumberedList,
    LineNumbers,
    CopyLineBreaks,
    Preview,
    Source,
    ToggleEditing,
    ZoomIn,
    ZoomOut,
    ResetReading,
    Wrap,
    Panel,
    Appearance,
    Info,
}

/// What is switched on for the current selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Selection {
    pub format: Format,
    pub checklist: bool,
    pub numbered: bool,
}

impl Default for Selection {
    fn default() -> Self {
        Selection {
            format: Format {
                bold: false,
                italic: false,
                underline: false,
                size: blankr_core::theme::NOTE_FONT_SIZE,
                line_spacing: 1.0,
                mixed_line_spacing: false,
                alignment: Align::Left,
            },
            checklist: false,
            numbered: false,
        }
    }
}

/// Everything the strip's appearance depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
    pub kind: DocumentKind,
    pub editing: bool,
    pub wraps: bool,
    pub selection: Selection,
    pub line_numbers: bool,
    pub copy_line_breaks: bool,
    pub reading: f64,
    /// Pixels per design unit.
    pub scale: f64,
}

#[derive(Clone, Copy)]
enum Element {
    Button(Tool, Button),
    Divider,
    Size,
    Spacing,
}

/// Which controls exist; the strip is rebuilt only when this changes.
type Shape = (DocumentKind, bool, u64);

struct State {
    model: Cell<Option<Model>>,
    tools: RefCell<Vec<Element>>,
    footer: RefCell<Vec<(Tool, Button)>>,
    /// Design-unit positions of dividers and the size label, in pixels.
    dividers: RefCell<Vec<i32>>,
    size_at: Cell<Option<i32>>,
    spacing_at: Cell<Option<i32>>,
    scroll: Cell<i32>,
    /// Whether some tools are out of sight.
    overflows: Cell<bool>,
    /// The window of the strip that holds the tools.
    strip: Cell<isize>,
}

pub struct SidePanel {
    pub view: Surface,
    /// Holds the tools, and cuts them off above the footer.
    strip: Surface,
    state: Rc<State>,
    shape: Cell<Option<Shape>>,
}

/// Symbol (or short text), whether it is on, and its tooltip.
fn appearance(tool: Tool, model: &Model) -> (&'static str, bool, &'static str) {
    use Tool::*;
    let format = model.selection.format;
    match tool {
        Attach => ("\u{E723}", false, "Attach image or file (Ctrl+Shift+A)"),
        Bold => ("\u{E8DD}", format.bold, "Bold (Ctrl+B)"),
        Italic => ("\u{E8DB}", format.italic, "Italic (Ctrl+I)"),
        Underline => ("\u{E8DC}", format.underline, "Underline (Ctrl+U)"),
        Larger => ("\u{E710}", false, "Larger text"),
        Smaller => ("\u{E738}", false, "Smaller text"),
        MoreSpacing => ("\u{E710}", false, "Increase line spacing"),
        LessSpacing => ("\u{E738}", false, "Decrease line spacing"),
        AlignLeft => ("\u{E8E4}", format.alignment == Align::Left, "Align left"),
        AlignCenter => ("\u{E8E3}", format.alignment == Align::Center, "Center"),
        AlignRight => ("\u{E8E2}", format.alignment == Align::Right, "Align right"),
        Checklist => ("\u{E9D5}", model.selection.checklist, "Checklist"),
        NumberedList => ("1.", model.selection.numbered, "Numbered list"),
        // "#" rather than a list icon, so it isn't mistaken for the numbered list.
        LineNumbers if model.line_numbers => ("#", true, "Hide line numbers (Ctrl+Shift+L)"),
        LineNumbers => ("#", false, "Show line numbers (Ctrl+Shift+L)"),
        CopyLineBreaks => ("", model.copy_line_breaks, "Include line breaks when copying"),
        Preview => ("\u{E890}", !model.editing, "Preview"),
        Source => ("\u{E70F}", model.editing, "Edit Markdown source"),
        ToggleEditing if model.editing => ("\u{E70F}", true, "Editing \u{2014} click to make read-only"),
        ToggleEditing => ("\u{E72E}", false, "Read-only \u{2014} click to edit"),
        ZoomIn => ("\u{E8A3}", false, "Zoom in (Ctrl++)"),
        ZoomOut => ("\u{E71F}", false, "Zoom out (Ctrl+-)"),
        ResetReading => ("", false, "Text size \u{2014} click for actual size (Ctrl+0)"),
        Wrap => ("\u{E751}", model.wraps, "Wrap long lines"),
        Panel => ("\u{E77F}", false, "Quick Notes & Clipboard"),
        // Drawn by hand: neither symbol font has a half-filled circle.
        Appearance => ("", false, "Appearance: System, Light or Dark"),
        Info => ("\u{E946}", false, "About blankr."),
    }
}

/// A tooltip without its shortcut: the button's name.
fn spoken(help: &str) -> &str {
    help.split(" (").next().unwrap_or(help)
}

fn disabled(tool: Tool, model: &Model) -> bool {
    match tool {
        Tool::ZoomIn => model.reading >= READING_RANGE.1,
        Tool::ZoomOut => model.reading <= READING_RANGE.0,
        Tool::MoreSpacing => !model.selection.format.mixed_line_spacing && model.selection.format.line_spacing >= 3.0,
        Tool::LessSpacing => !model.selection.format.mixed_line_spacing && model.selection.format.line_spacing <= 1.0,
        _ => false,
    }
}

fn paint(canvas: &Canvas, tool: Tool, model: &Model, button: ButtonState) {
    let scale = model.scale;
    let bounds = canvas.bounds();
    canvas.fill(bounds, window_fill());
    let (glyph, active, _) = appearance(tool, model);
    let accent = themed(ACCENT);
    if tool == Tool::CopyLineBreaks {
        let side = (13.0 * scale).round() as i32;
        let (x, y) = ((canvas.width - side) / 2, (canvas.height - side) / 2);
        let square = RECT { left: x, top: y, right: x + side, bottom: y + side };
        if active {
            canvas.round(square, 3.0 * scale, accent);
            canvas.text("\u{E73E}", square, &icon_font(9.0 * scale), rgb(0xFFFFFF), Align::Center);
        } else {
            canvas.outline(square, 3.0 * scale, themed(TERTIARY_TEXT), scale.max(1.0));
        }
        if button.focused {
            canvas.outline(bounds, 5.0 * scale, accent, scale.max(1.0));
        }
        return;
    }
    if active {
        canvas.round(bounds, 5.0 * scale, Rgba { a: 0.12, ..accent });
    }
    if (button.hover || button.pressed) && !disabled(tool, model) {
        let strength = if button.pressed { 0.10 } else { 0.06 };
        canvas.round(bounds, 5.0 * scale, Rgba { a: strength, ..themed(TEXT) });
    }
    if button.focused {
        canvas.outline(bounds, 5.0 * scale, accent, scale.max(1.0));
    }
    let mut tint = if active { accent } else { ink(themed(SECONDARY_TEXT)) };
    if tool == Tool::Info {
        tint = ink(themed(TERTIARY_TEXT));
    }
    if disabled(tool, model) {
        tint = Rgba { a: 0.35, ..tint };
    }
    match tool {
        Tool::ResetReading => {
            let text = format!("{}%", Zoom::percent(model.reading));
            let color = themed(if model.reading == 1.0 { TERTIARY_TEXT } else { SECONDARY_TEXT });
            canvas.text(&text, bounds, &Font::mono(9.5 * scale), ink(color), Align::Center);
        }
        Tool::NumberedList | Tool::LineNumbers => {
            let font = if active { Font::semibold(13.0 * scale) } else { Font::ui(13.0 * scale) };
            canvas.text(glyph, bounds, &font, tint, Align::Center);
        }
        Tool::Appearance => half_circle(canvas, scale, tint),
        _ => canvas.text(glyph, bounds, &icon_font(13.0 * scale), tint, Align::Center),
    }
}

/// A circle with its left half filled: light and dark.
fn half_circle(canvas: &Canvas, scale: f64, tint: Rgba) {
    let center = (f64::from(canvas.width) / 2.0, f64::from(canvas.height) / 2.0);
    let radius = 6.0 * scale;
    canvas.arc(center, radius, 1.2 * scale, 1.0, tint);
    const STEPS: u32 = 24;
    // From the top, round the left side, to the bottom.
    let half: Vec<(f64, f64)> = (0..=STEPS)
        .map(|step| {
            let angle = std::f64::consts::PI * f64::from(step) / f64::from(STEPS);
            (center.0 - radius * angle.sin(), center.1 - radius * angle.cos())
        })
        .collect();
    canvas.polygon(&half, tint);
}

impl SidePanel {
    pub fn new(parent: HWND) -> SidePanel {
        let state = Rc::new(State {
            model: Cell::new(None),
            tools: RefCell::default(),
            footer: RefCell::default(),
            dividers: RefCell::default(),
            size_at: Cell::new(None),
            spacing_at: Cell::new(None),
            scroll: Cell::new(0),
            overflows: Cell::new(false),
            strip: Cell::new(0),
        });
        let painted = state.clone();
        let wheel = state.clone();
        let view = Surface::new(
            parent,
            move |canvas| {
                canvas.fill(canvas.bounds(), window_fill());
                canvas.fill(RECT { right: 1, ..canvas.bounds() }, themed(SEPARATOR));
                let Some(model) = painted.model.get() else { return };
                // A line over the footer shows that there is more to scroll to.
                if painted.overflows.get() {
                    let half = (12.0 * model.scale).round() as i32;
                    let (width, top) = (canvas.width, canvas.height - footer_height(model.scale));
                    let line = RECT { left: width / 2 - half, top, right: width / 2 + half, bottom: top + 1 };
                    canvas.fill(line, themed(SEPARATOR));
                }
            },
            move |hwnd, message, wparam: WPARAM, _| {
                if message != WM_MOUSEWHEEL {
                    return None;
                }
                let turned = (wparam.0 >> 16) as i16;
                wheel.scroll.set(wheel.scroll.get() - i32::from(turned) / 3);
                place(&wheel, hwnd);
                Some(LRESULT(0))
            },
        );
        // Wheel turns over the tools pass up to the view above.
        let painted = state.clone();
        let strip = Surface::new(
            view.hwnd,
            move |canvas| {
                canvas.fill(canvas.bounds(), window_fill());
                canvas.fill(RECT { right: 1, ..canvas.bounds() }, themed(SEPARATOR));
                let Some(model) = painted.model.get() else { return };
                let scale = model.scale;
                let scroll = painted.scroll.get();
                let width = canvas.width;
                for &y in painted.dividers.borrow().iter() {
                    let half = (12.0 * scale).round() as i32;
                    let top = y - scroll;
                    let line = RECT { left: width / 2 - half, top, right: width / 2 + half, bottom: top + 1 };
                    canvas.fill(line, themed(SEPARATOR));
                }
                if let Some(y) = painted.size_at.get() {
                    let top = y - scroll;
                    let area = RECT { left: 0, top, right: width, bottom: top + (13.0 * scale).round() as i32 };
                    let text = format!("{}", model.selection.format.size as i64);
                    let color = ink(themed(TERTIARY_TEXT));
                    canvas.text(&text, area, &Font::mono(10.0 * scale), color, Align::Center);
                }
                if let Some(y) = painted.spacing_at.get() {
                    let top = y - scroll;
                    let area = RECT { left: 0, top, right: width, bottom: top + (13.0 * scale).round() as i32 };
                    let format = model.selection.format;
                    let text = if format.mixed_line_spacing {
                        "\u{2014}".to_owned()
                    } else {
                        format!("{:.1}\u{00D7}", format.line_spacing)
                    };
                    canvas.text(&text, area, &Font::mono(9.0 * scale), ink(themed(TERTIARY_TEXT)), Align::Center);
                }
            },
            |_, _, _, _| None,
        );
        state.strip.set(strip.hwnd.0 as isize);
        SidePanel { view, strip, state, shape: Cell::new(None) }
    }

    pub fn width(scale: f64) -> f64 {
        44.0 * scale
    }

    pub fn show(&self, model: Model) {
        let previous = self.state.model.replace(Some(model));
        let code_editing = model.kind != DocumentKind::Markdown || model.editing;
        let shape = (model.kind, code_editing, model.scale.to_bits());
        if self.shape.replace(Some(shape)) != Some(shape) {
            self.build(&model);
            self.state.scroll.set(0);
        } else if previous == Some(model) {
            return;
        }
        self.update(previous.as_ref(), &model);
        self.layout();
    }

    fn button(&self, parent: HWND, tool: Tool, model: &Model) -> Button {
        let state = self.state.clone();
        let (_, _, help) = appearance(tool, model);
        let button = Button::new(parent, spoken(help), move |canvas, pressed| {
            if let Some(model) = state.model.get() {
                paint(canvas, tool, &model, pressed);
            }
        })
        .on_click(move || {
            super::with(|app| app.run(tool));
        });
        tooltip(button.hwnd, help);
        button
    }

    fn build(&self, model: &Model) {
        for element in self.state.tools.borrow_mut().drain(..) {
            if let Element::Button(_, button) = element {
                destroy(button.hwnd);
            }
        }
        for (_, button) in self.state.footer.borrow_mut().drain(..) {
            destroy(button.hwnd);
        }
        use Tool::*;
        let mut layout: Vec<Option<Tool>> = Vec::new();
        let divider = None;
        let mut size_after = None;
        let mut spacing_after = None;
        if !model.kind.is_viewer() {
            layout.extend([Some(Attach), divider]);
            layout.extend([Some(Bold), Some(Italic), Some(Underline), divider, Some(Larger)]);
            size_after = Some(layout.len());
            layout.extend([Some(Smaller), divider, Some(MoreSpacing)]);
            spacing_after = Some(layout.len());
            layout.extend([Some(LessSpacing), divider, Some(AlignLeft), Some(AlignCenter), Some(AlignRight), divider]);
            layout.extend([Some(Checklist), Some(NumberedList), divider, Some(LineNumbers), Some(CopyLineBreaks)]);
        } else {
            if model.kind == DocumentKind::Markdown {
                layout.extend([Some(Preview), Some(Source)]);
            } else {
                layout.push(Some(ToggleEditing));
            }
            layout.extend([divider, Some(ZoomIn), Some(ResetReading), Some(ZoomOut)]);
            if model.kind != DocumentKind::Markdown || model.editing {
                layout.extend([divider, Some(LineNumbers), Some(Wrap)]);
            }
        }
        let mut tools = Vec::new();
        for (index, item) in layout.into_iter().enumerate() {
            if size_after == Some(index) {
                tools.push(Element::Size);
            }
            if spacing_after == Some(index) {
                tools.push(Element::Spacing);
            }
            tools.push(match item {
                Some(tool) => Element::Button(tool, self.button(self.strip.hwnd, tool, model)),
                None => Element::Divider,
            });
        }
        *self.state.tools.borrow_mut() = tools;
        let footer =
            [Panel, Appearance, Info].into_iter().map(|t| (t, self.button(self.view.hwnd, t, model))).collect();
        *self.state.footer.borrow_mut() = footer;
    }

    fn update(&self, previous: Option<&Model>, model: &Model) {
        let tools = self.state.tools.borrow().clone();
        let footer = self.state.footer.borrow().clone();
        let buttons = tools.iter().filter_map(|e| match e {
            Element::Button(tool, button) => Some((*tool, *button)),
            _ => None,
        });
        for (tool, button) in buttons.chain(footer) {
            let help = appearance(tool, model).2;
            if previous.is_some_and(|p| appearance(tool, p).2 != help) {
                tooltip(button.hwnd, help);
                // Screen readers say what the button does now, not what it did at first.
                set_window_text(button.hwnd, spoken(help));
            }
            button.set_enabled(!disabled(tool, model));
            invalidate(button.hwnd);
        }
    }

    pub fn layout(&self) {
        place(&self.state, self.view.hwnd);
    }

    /// Where a footer button's menu opens: at the button.
    pub fn menu_position(&self, tool: Tool) -> POINT {
        let button = self.state.footer.borrow().iter().find(|(t, _)| *t == tool).map(|(_, b)| *b);
        let area = button.map_or_else(|| window_rect(self.view.hwnd), |b| window_rect(b.hwnd));
        POINT { x: area.left, y: area.top }
    }

    pub fn theme_changed(&self) {
        redraw_all(self.view.hwnd);
    }
}

/// How much of the bottom the footer takes: three buttons, 10, 4 + 10 apart, then 12,
/// with 6 above the first.
fn footer_height(scale: f64) -> i32 {
    let px = |v: f64| (v * scale).round() as i32;
    px(6.0) + px(28.0) * 3 + px(10.0) * 2 + px(4.0) + px(12.0)
}

/// Tools stack from the top and scroll when they don't fit; the footer stays at the
/// bottom.
fn place(state: &State, view: HWND) {
    let Some(model) = state.model.get() else { return };
    let scale = model.scale;
    let px = |v: f64| (v * scale).round() as i32;
    let (_, available) = client_size(view);
    let width = px(44.0);
    let spacing = px(10.0);
    let side = px(28.0);
    let centered = |w: i32| (width - w) / 2;
    let tools = state.tools.borrow().clone();
    let footer = state.footer.borrow().clone();
    let mut dividers = Vec::new();
    let mut size_at = None;
    let mut spacing_at = None;
    // Measured first, so the scroll range is known before anything moves.
    let mut y = px(12.0) + spacing;
    let mut spots = Vec::new();
    for element in &tools {
        let height = match element {
            Element::Button(tool, button) => {
                let (w, h) = match tool {
                    Tool::ResetReading => (px(36.0), px(16.0)),
                    Tool::CopyLineBreaks => (side, px(20.0)),
                    _ => (side, side),
                };
                spots.push((*button, centered(w), y, w, h));
                h
            }
            Element::Divider => {
                dividers.push(y + px(2.0));
                1 + px(4.0)
            }
            Element::Size => {
                size_at = Some(y);
                px(13.0)
            }
            Element::Spacing => {
                spacing_at = Some(y);
                px(13.0)
            }
        };
        y += height + spacing;
    }
    let above = (available - footer_height(scale)).max(0);
    let overflows = y > above;
    state.overflows.set(overflows);
    state.scroll.set(state.scroll.get().clamp(0, (y - above).max(0)));
    let scroll = state.scroll.get();
    *state.dividers.borrow_mut() = dividers;
    state.size_at.set(size_at);
    state.spacing_at.set(spacing_at);
    let strip = HWND(state.strip.get() as *mut _);
    move_window(strip, 0, 0, width, above);
    invalidate(strip);
    for (button, x, y, w, h) in spots {
        move_window(button.hwnd, x, y - scroll, w, h);
        invalidate(button.hwnd);
    }
    let mut y = available - footer_height(scale) + px(6.0);
    for (index, (_, button)) in footer.iter().enumerate() {
        move_window(button.hwnd, centered(side), y, side, side);
        invalidate(button.hwnd);
        y += side + spacing + if index == 1 { px(4.0) } else { 0 };
    }
    invalidate(view);
}
