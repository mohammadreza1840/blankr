//! The tool strip on the right: note tools or viewer tools, with the panel shortcut,
//! theme switch and info button pinned to the bottom.

use std::cell::{Cell, RefCell};

use blankr_core::{DocumentKind, zoom::READING_RANGE, zoom::Zoom};
use blankr_ui::mac::{
    Backdrop, Edge, IconButton, Style, font, label, mtm, ns, place_text, rect, separator, text_width,
};
use objc2::rc::Retained;
use objc2::sel;
use objc2_app_kit::{
    NSButton, NSColor, NSControlSize, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSFontWeightRegular,
    NSFontWeightSemibold, NSMenu, NSPopover, NSPopoverBehavior, NSScrollView, NSTextAlignment, NSTextField, NSView,
    NSViewController,
};
use objc2_foundation::{NSPoint, NSRectEdge, NSSize};

use super::formatting::State;

/// A command a tool button runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    Bold,
    Italic,
    Underline,
    Larger,
    Smaller,
    AlignLeft,
    AlignCenter,
    AlignRight,
    Checklist,
    NumberedList,
    Attach,
    LineNumbers,
    Preview,
    Source,
    ToggleEditing,
    ZoomIn,
    ZoomOut,
    ResetReading,
    Wrap,
    Panel,
    Appearance,
}

/// Everything the strip's appearance depends on.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub kind: DocumentKind,
    pub editing: bool,
    pub wraps: bool,
    pub format: State,
    pub line_numbers: bool,
    pub copy_line_breaks: bool,
    pub reading: f64,
    pub scale: f64,
}

enum Element {
    Button(Tool, Retained<IconButton>),
    Divider(Retained<Backdrop>),
    Size(Retained<NSTextField>),
    Checkbox(Retained<NSButton>),
}

/// Which controls exist; the strip is rebuilt only when this changes.
type Shape = (DocumentKind, bool, f64);

pub struct SidePanel {
    pub view: Retained<Backdrop>,
    scroll: Retained<NSScrollView>,
    content: Retained<Backdrop>,
    tools: RefCell<Vec<Element>>,
    footer: RefCell<Vec<(Tool, Retained<IconButton>)>>,
    info: RefCell<Option<Retained<IconButton>>>,
    shape: Cell<Option<Shape>>,
    scale: Cell<f64>,
    popover: RefCell<Option<Retained<NSPopover>>>,
}

fn button(tool: Tool, scale: f64) -> Retained<IconButton> {
    IconButton::new(Style::tool(scale), "", move || {
        super::with(|app| app.run(tool));
    })
}

impl SidePanel {
    pub fn new() -> SidePanel {
        let view = Backdrop::new(None, &[Edge::Left]);
        let content = Backdrop::new(None, &[]);
        let scroll = NSScrollView::new(mtm());
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(false);
        scroll.setVerticalScrollElasticity(objc2_app_kit::NSScrollElasticity::Automatic);
        scroll.setDocumentView(Some(&content));
        view.addSubview(&scroll);
        SidePanel {
            view,
            scroll,
            content,
            tools: RefCell::default(),
            footer: RefCell::default(),
            info: RefCell::default(),
            shape: Cell::new(None),
            scale: Cell::new(1.0),
            popover: RefCell::default(),
        }
    }

    pub fn width(scale: f64) -> f64 {
        44.0 * scale
    }

    pub fn show(&self, model: &Model) {
        let code_editing = model.kind != DocumentKind::Markdown || model.editing;
        let shape = (model.kind, code_editing, model.scale);
        if self.shape.replace(Some(shape)) != Some(shape) {
            self.build(model);
        }
        self.update(model);
        self.layout();
    }

    fn build(&self, model: &Model) {
        let scale = model.scale;
        self.scale.set(scale);
        let old: Vec<Retained<NSView>> = self.content.subviews().to_vec();
        for view in old {
            view.removeFromSuperview();
        }
        let mut tools = Vec::new();
        let add = |element: Element, tools: &mut Vec<Element>| {
            match &element {
                Element::Button(_, b) => self.content.addSubview(b),
                Element::Divider(d) => self.content.addSubview(d),
                Element::Size(t) => self.content.addSubview(t),
                Element::Checkbox(c) => self.content.addSubview(c),
            }
            tools.push(element);
        };
        let tool = |t: Tool| Element::Button(t, button(t, scale));
        let divider = || Element::Divider(Backdrop::new(Some(separator()), &[]));
        use Tool::*;
        if !model.kind.is_viewer() {
            for t in [Bold, Italic, Underline] {
                add(tool(t), &mut tools);
            }
            add(divider(), &mut tools);
            add(tool(Larger), &mut tools);
            // SAFETY: AppKit's weight constant.
            let digits = unsafe { NSFont::monospacedSystemFontOfSize_weight(10.0 * scale, NSFontWeightRegular) };
            let size = label("", &digits, &NSColor::tertiaryLabelColor());
            size.setAlignment(NSTextAlignment::Center);
            add(Element::Size(size), &mut tools);
            add(tool(Smaller), &mut tools);
            add(divider(), &mut tools);
            for t in [AlignLeft, AlignCenter, AlignRight] {
                add(tool(t), &mut tools);
            }
            add(divider(), &mut tools);
            add(tool(Checklist), &mut tools);
            add(tool(NumberedList), &mut tools);
            add(tool(Attach), &mut tools);
            add(divider(), &mut tools);
            add(tool(LineNumbers), &mut tools);
            // SAFETY: a checkbox with no title, wired up below.
            let checkbox = unsafe { NSButton::checkboxWithTitle_target_action(&ns(""), None, None, mtm()) };
            let help = ns("Include line breaks when copying");
            checkbox.setToolTip(Some(&help));
            checkbox.setControlSize(NSControlSize::Regular);
            // The first responder chain delivers this to the app delegate.
            unsafe { checkbox.setAction(Some(sel!(toggleCopyLineBreaks:))) };
            use objc2_app_kit::NSAccessibility;
            checkbox.setAccessibilityLabel(Some(&help));
            add(Element::Checkbox(checkbox), &mut tools);
        } else {
            if model.kind == DocumentKind::Markdown {
                add(tool(Preview), &mut tools);
                add(tool(Source), &mut tools);
            } else {
                add(tool(ToggleEditing), &mut tools);
            }
            add(divider(), &mut tools);
            add(tool(ZoomIn), &mut tools);
            add(tool(ResetReading), &mut tools);
            add(tool(ZoomOut), &mut tools);
            if model.kind != DocumentKind::Markdown || model.editing {
                add(divider(), &mut tools);
                add(tool(LineNumbers), &mut tools);
                add(tool(Wrap), &mut tools);
            }
        }
        *self.tools.borrow_mut() = tools;

        let footer: Vec<(Tool, Retained<IconButton>)> =
            [Panel, Appearance].into_iter().map(|t| (t, button(t, scale))).collect();
        for (_, b) in &footer {
            self.content.addSubview(b);
        }
        *self.footer.borrow_mut() = footer;
        let style = Style { tint: NSColor::quaternaryLabelColor(), ..Style::tool(scale) };
        let info = IconButton::new(style, "About blankr.", || {
            super::with(|app| app.toggle_info());
        });
        // SAFETY: AppKit's weight constant.
        info.set_symbol("info.circle", 12.0 * scale, unsafe { NSFontWeightRegular });
        self.content.addSubview(&info);
        *self.info.borrow_mut() = Some(info);
    }

    fn update(&self, model: &Model) {
        let scale = model.scale;
        let format = model.format;
        let (mac_left, mac_center, mac_right) =
            (NSTextAlignment::Left, NSTextAlignment::Center, NSTextAlignment::Right);
        let appearance = |tool: Tool| -> (&'static str, bool, &'static str) {
            use Tool::*;
            match tool {
                Bold => ("bold", format.bold, "Bold"),
                Italic => ("italic", format.italic, "Italic"),
                Underline => ("underline", format.underline, "Underline"),
                Larger => ("plus", false, "Larger text"),
                Smaller => ("minus", false, "Smaller text"),
                AlignLeft => ("text.alignleft", format.alignment == mac_left, "Align left"),
                AlignCenter => ("text.aligncenter", format.alignment == mac_center, "Center"),
                AlignRight => ("text.alignright", format.alignment == mac_right, "Align right"),
                Checklist => ("checklist", format.checklist, "Checklist"),
                NumberedList => ("list.number", format.numbered, "Numbered list"),
                Attach => ("paperclip", false, "Attach image or file"),
                // "#" rather than a list icon, so it isn't mistaken for the numbered list.
                LineNumbers => (
                    "number",
                    model.line_numbers,
                    if model.line_numbers {
                        "Hide line numbers (\u{2325}\u{2318}L)"
                    } else {
                        "Show line numbers (\u{2325}\u{2318}L)"
                    },
                ),
                Preview => ("eye", !model.editing, "Preview"),
                Source => ("pencil", model.editing, "Edit Markdown source"),
                ToggleEditing if model.editing => ("pencil", true, "Editing \u{2014} click to make read-only"),
                ToggleEditing => ("lock", false, "Read-only \u{2014} click to edit"),
                ZoomIn => ("plus.magnifyingglass", false, "Zoom in (\u{2318}+)"),
                ZoomOut => ("minus.magnifyingglass", false, "Zoom out (\u{2318}-)"),
                Wrap => ("arrow.turn.down.left", model.wraps, "Wrap long lines"),
                Panel => ("list.clipboard", false, "Quick Notes & Clipboard"),
                Appearance => ("circle.lefthalf.filled", false, "Appearance: System, Light or Dark"),
                ResetReading => ("", false, ""),
            }
        };
        let apply = |tool: Tool, button: &IconButton| {
            if tool == Tool::ResetReading {
                let percent = Zoom::percent(model.reading);
                // SAFETY: AppKit's weight constant.
                let digits = unsafe { NSFont::monospacedSystemFontOfSize_weight(9.5 * scale, NSFontWeightRegular) };
                let color =
                    if model.reading == 1.0 { NSColor::tertiaryLabelColor() } else { NSColor::secondaryLabelColor() };
                button.set_text(&format!("{percent}%"), &digits, &color);
                button.set_help("Text size \u{2014} click for actual size (\u{2318}0)");
                return;
            }
            let (symbol, active, help) = appearance(tool);
            // SAFETY: AppKit's weight constants.
            let weight = unsafe { if active { NSFontWeightSemibold } else { NSFontWeightRegular } };
            button.set_symbol(symbol, 13.0 * scale, weight);
            button.set_active(active);
            button.set_help(help);
            match tool {
                Tool::ZoomIn => button.set_disabled(model.reading >= READING_RANGE.1),
                Tool::ZoomOut => button.set_disabled(model.reading <= READING_RANGE.0),
                _ => {}
            }
        };
        for element in self.tools.borrow().iter() {
            match element {
                Element::Button(tool, button) => apply(*tool, button),
                Element::Size(text) => text.setStringValue(&ns(&format!("{}", format.size as i64))),
                Element::Checkbox(checkbox) => checkbox.setState(if model.copy_line_breaks {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                }),
                Element::Divider(_) => {}
            }
        }
        for (tool, button) in self.footer.borrow().iter() {
            apply(*tool, button);
        }
    }

    /// Tools stack from the top; the footer sits at the bottom, or below the tools when the
    /// window is too short for both, in which case the strip scrolls.
    pub fn layout(&self) {
        let scale = self.scale.get();
        let size = self.view.bounds().size;
        self.scroll.setFrame(rect(0.0, 0.0, size.width, size.height));
        let width = 44.0 * scale;
        let spacing = 10.0 * scale;
        let side = 28.0 * scale;
        let centered = |w: f64| ((width - w) / 2.0).round();
        let mut y = 12.0 * scale + spacing;
        for element in self.tools.borrow().iter() {
            let height = match element {
                Element::Button(tool, button) => {
                    let (w, h) = if *tool == Tool::ResetReading { (36.0 * scale, 16.0 * scale) } else { (side, side) };
                    button.setFrame(rect(centered(w), y, w, h));
                    h
                }
                Element::Divider(line) => {
                    line.setFrame(rect(centered(24.0 * scale), y + 2.0 * scale, 24.0 * scale, 1.0));
                    1.0 + 4.0 * scale
                }
                Element::Size(text) => {
                    let h = text.fittingSize().height;
                    text.setFrame(rect(0.0, y, width, h));
                    h
                }
                Element::Checkbox(checkbox) => {
                    let fit = checkbox.fittingSize();
                    checkbox.setFrame(rect(centered(fit.width), y + 2.0 * scale, fit.width, fit.height));
                    fit.height + 4.0 * scale
                }
            };
            y += height + spacing;
        }
        // Panel, 10, appearance, 4 + 10, info, 12.
        let footer_height = side * 3.0 + spacing * 2.0 + 4.0 * scale + 12.0 * scale;
        let height = size.height.max(y + footer_height);
        let mut y = height - footer_height;
        for (index, (_, button)) in self.footer.borrow().iter().enumerate() {
            button.setFrame(rect(centered(side), y, side, side));
            y += side + spacing + if index == 1 { 4.0 * scale } else { 0.0 };
        }
        if let Some(info) = self.info.borrow().as_ref() {
            info.setFrame(rect(centered(side), y, side, side));
        }
        self.content.setFrame(rect(0.0, 0.0, size.width, height));
    }

    /// The theme choices, beside their button.
    pub fn show_appearance_menu(&self) {
        let footer = self.footer.borrow();
        let Some((_, button)) = footer.iter().find(|(tool, _)| *tool == Tool::Appearance) else { return };
        let button = button.clone();
        // Showing a menu runs the event loop, so nothing stays borrowed.
        drop(footer);
        let menu = NSMenu::new(mtm());
        super::menu::appearance_items(&menu);
        let beside = NSPoint::new(-6.0, button.bounds().size.height);
        // After the click that asked for it has finished.
        blankr_ui::mac::after(0.0, move || {
            menu.popUpMenuPositioningItem_atLocation_inView(None, beside, Some(&button));
        });
    }

    pub fn toggle_info(&self) {
        if let Some(popover) = self.popover.borrow_mut().take()
            && popover.isShown()
        {
            popover.close();
            return;
        }
        let Some(anchor) = self.info.borrow().clone() else { return };
        let mtm = mtm();
        let body = Backdrop::new(None, &[]);
        // SAFETY: AppKit's weight constants.
        let (regular, semibold) = unsafe { (NSFontWeightRegular, NSFontWeightSemibold) };
        let lines: [(&str, f64, bool, Retained<NSColor>); 4] = [
            ("blankr.", 13.0, true, NSColor::labelColor()),
            ("Sabiq Sabry", 11.0, false, NSColor::secondaryLabelColor()),
            ("novusian", 11.0, false, NSColor::secondaryLabelColor()),
            ("\u{00A9} 2026 novusian. All rights reserved.", 10.0, false, NSColor::tertiaryLabelColor()),
        ];
        let mut y = 14.0;
        let mut widest: f64 = 0.0;
        for (index, (text, size, bold, color)) in lines.iter().enumerate() {
            let field = label(text, &font(*size, if *bold { semibold } else { regular }), color);
            let fit = field.fittingSize();
            if index == 3 {
                y += 2.0;
            }
            let width = text_width(&field);
            place_text(&field, rect(14.0, y, width, fit.height));
            body.addSubview(&field);
            widest = widest.max(width);
            y += fit.height + 4.0;
        }
        let size = NSSize::new(widest + 28.0, y - 4.0 + 14.0);
        body.setFrame(rect(0.0, 0.0, size.width, size.height));
        let controller = NSViewController::new(mtm);
        controller.setView(&body);
        let popover = NSPopover::new(mtm);
        popover.setContentViewController(Some(&controller));
        popover.setContentSize(size);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.showRelativeToRect_ofView_preferredEdge(anchor.bounds(), &anchor, NSRectEdge::MinX);
        *self.popover.borrow_mut() = Some(popover);
    }
}
