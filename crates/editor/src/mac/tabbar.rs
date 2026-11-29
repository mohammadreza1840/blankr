//! The row of tabs. A single click selects, a double click renames.

use std::cell::{Cell, OnceCell, RefCell};

use blankr_ui::mac::{
    Backdrop, Debounce, Edge, IconButton, Style, chrome, font, idle_tab, label, mtm, ns, place_text, rect, selected_tab, separator, text_width,
};
use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityRadioButtonRole, NSBezierPath, NSColor, NSControl, NSControlTextEditingDelegate, NSEvent, NSFocusRingType, NSFontWeightMedium,
    NSFontWeightRegular, NSFontWeightSemibold, NSScrollView, NSTextField, NSTextFieldDelegate, NSTextView, NSView,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSRect};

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

pub struct ChipIvars {
    id: String,
    custom_title: String,
    selected: Cell<bool>,
    scale: Cell<f64>,
    label: OnceCell<Retained<NSTextField>>,
    close: OnceCell<Retained<IconButton>>,
    field: RefCell<Option<Retained<NSTextField>>>,
}

define_class!(
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrTabChip"]
    #[ivars = ChipIvars]
    struct Chip;

    impl Chip {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let selected = self.ivars().selected.get();
            let radius = 5.0 * self.ivars().scale.get();
            let shape = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), radius, radius);
            if selected { selected_tab() } else { idle_tab() }.setFill();
            shape.fill();
            if selected {
                NSColor::controlAccentColor().colorWithAlphaComponent(0.12).setFill();
                shape.fill();
                let bounds = self.bounds();
                let inner = rect(0.5, 0.5, bounds.size.width - 1.0, bounds.size.height - 1.0);
                let border = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inner, radius, radius);
                separator().setStroke();
                border.stroke();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let id = self.ivars().id.clone();
            let renaming = event.clickCount() >= 2;
            super::with(|app| app.tab_clicked(&id, renaming));
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        // VoiceOver selects a tab the way a click does.
        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            let id = self.ivars().id.clone();
            blankr_ui::mac::after(0.0, move || {
                super::with(|app| app.tab_clicked(&id, false));
            });
            true
        }
    }
);

impl Chip {
    fn new(info: &TabInfo, scale: f64) -> Retained<Chip> {
        let this = Chip::alloc(mtm()).set_ivars(ChipIvars {
            id: info.id.clone(),
            custom_title: info.custom_title.clone().unwrap_or_default(),
            selected: Cell::new(info.selected),
            scale: Cell::new(scale),
            label: OnceCell::new(),
            close: OnceCell::new(),
            field: RefCell::new(None),
        });
        // SAFETY: NSView's designated initializer.
        let this: Retained<Chip> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };

        // SAFETY: AppKit's weight constants.
        let (regular, semibold) = unsafe { (NSFontWeightRegular, NSFontWeightSemibold) };
        let color = if info.selected { NSColor::labelColor() } else { NSColor::secondaryLabelColor() };
        let title = label(&info.title, &font(12.0 * scale, if info.selected { semibold } else { regular }), &color);
        this.addSubview(&title);
        let _ = this.ivars().label.set(title);

        let id = info.id.clone();
        let style = Style { tint: NSColor::tertiaryLabelColor(), ..Style::tool(scale) };
        let close = IconButton::new(style, "Close tab", move || {
            super::with(|app| app.close_tab(&id));
        });
        // SAFETY: AppKit's weight constant.
        close.set_symbol("xmark", 9.0 * scale, unsafe { NSFontWeightMedium });
        this.addSubview(&close);
        let _ = this.ivars().close.set(close);

        this.setAccessibilityElement(true);
        // SAFETY: AppKit's role constant.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilityRadioButtonRole }));
        this.setAccessibilityLabel(Some(&ns(&format!("Tab {}", info.title))));
        let path = info.path.as_deref().map(ns);
        this.setToolTip(path.as_deref());
        this
    }

    /// Sizes the chip for its content and returns the width.
    fn layout_chip(&self) -> f64 {
        let ivars = self.ivars();
        let scale = ivars.scale.get();
        let height = 30.0 * scale;
        let title_width = match ivars.field.borrow().as_ref() {
            Some(field) => text_width(field).clamp(64.0 * scale, 160.0 * scale),
            None => ivars.label.get().map_or(0.0, |l| text_width(l).clamp(48.0 * scale, 160.0 * scale)),
        };
        let place = |view: &NSView| {
            let text_height = view.fittingSize().height;
            place_text(view, rect(8.0 * scale, ((height - text_height) / 2.0).round(), title_width, text_height));
        };
        if let Some(label) = ivars.label.get() {
            place(label);
        }
        if let Some(field) = ivars.field.borrow().as_ref() {
            place(field);
        }
        if let Some(close) = ivars.close.get() {
            let x = 8.0 * scale + title_width + 2.0 * scale;
            close.setFrame(rect(x, 7.0 * scale, 16.0 * scale, 16.0 * scale));
        }
        title_width + (8.0 + 2.0 + 16.0 + 8.0) * scale
    }
}

define_class!(
    // SAFETY: NSObject allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrRenameDelegate"]
    struct Rename;

    unsafe impl NSObjectProtocol for Rename {}

    unsafe impl NSControlTextEditingDelegate for Rename {
        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, notification: &NSNotification) {
            let field = notification.object().and_then(|o| o.downcast::<NSTextField>().ok());
            if let Some(field) = field {
                let draft = field.stringValue().to_string();
                super::with(|app| app.rename_draft(&draft));
            }
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, _control: &NSControl, _editor: &NSTextView, command: Sel) -> bool {
            let done = command == sel!(insertNewline:) || command == sel!(cancelOperation:);
            if done {
                blankr_ui::mac::after(0.0, || {
                    super::with(|app| app.finish_rename());
                });
            }
            done
        }
    }

    unsafe impl NSTextFieldDelegate for Rename {}
);

pub struct TabBar {
    pub view: Retained<Backdrop>,
    scroll: Retained<NSScrollView>,
    strip: Retained<Backdrop>,
    add: Retained<IconButton>,
    chips: RefCell<Vec<Retained<Chip>>>,
    shown: RefCell<(Vec<TabInfo>, f64)>,
    rename: Retained<Rename>,
    /// Delays a single click, so it doesn't redraw the tab a double click is renaming.
    pub click: Debounce,
}

impl TabBar {
    pub fn new() -> TabBar {
        let mtm = mtm();
        let view = Backdrop::new(Some(chrome()), &[Edge::Bottom]);
        let strip = Backdrop::new(None, &[]);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasHorizontalScroller(false);
        scroll.setHasVerticalScroller(false);
        scroll.setHorizontalScrollElasticity(objc2_app_kit::NSScrollElasticity::Automatic);
        scroll.setVerticalScrollElasticity(objc2_app_kit::NSScrollElasticity::None);
        scroll.setDocumentView(Some(&strip));
        view.addSubview(&scroll);
        let style = Style { tint: NSColor::secondaryLabelColor(), ..Style::tool(1.0) };
        let add = IconButton::new(style, "New tab", || {
            super::with(|app| app.new_tab());
        });
        view.addSubview(&add);
        // SAFETY: plain NSObject initialization.
        let rename: Retained<Rename> = unsafe { msg_send![Rename::alloc(mtm), init] };
        TabBar {
            view,
            scroll,
            strip,
            add,
            chips: RefCell::new(Vec::new()),
            shown: RefCell::new((Vec::new(), 0.0)),
            rename,
            click: Debounce::default(),
        }
    }

    pub fn height(scale: f64) -> f64 {
        42.0 * scale
    }

    /// Redraws the tabs when anything about them changed.
    pub fn show(&self, tabs: Vec<TabInfo>, scale: f64) {
        let new = (tabs, scale);
        if *self.shown.borrow() == new {
            return;
        }
        let selection_moved = selected(&self.shown.borrow().0) != selected(&new.0);
        // Take the old chips out before touching AppKit, which may call back.
        let old: Vec<Retained<Chip>> = self.chips.borrow_mut().drain(..).collect();
        for chip in old {
            chip.removeFromSuperview();
        }
        let chips: Vec<Retained<Chip>> = new.0.iter().map(|t| Chip::new(t, scale)).collect();
        for chip in &chips {
            self.strip.addSubview(chip);
        }
        *self.chips.borrow_mut() = chips;
        *self.shown.borrow_mut() = new;
        // SAFETY: AppKit's weight constant.
        self.add.set_symbol("plus", 12.0 * scale, unsafe { NSFontWeightMedium });
        self.layout();
        if selection_moved {
            self.reveal_selected();
        }
    }

    pub fn layout(&self) {
        let scale = self.shown.borrow().1;
        let size = self.view.bounds().size;
        let add_width = 28.0 * scale;
        let scroll_width = (size.width - add_width - 10.0 * scale).max(0.0);
        self.scroll.setFrame(rect(0.0, 0.0, scroll_width, (size.height - 1.0).max(0.0)));
        self.add.setFrame(rect(scroll_width, (size.height - add_width) / 2.0, add_width, add_width));
        let mut x = 10.0 * scale;
        for chip in self.chips.borrow().iter() {
            let width = chip.layout_chip();
            chip.setFrame(rect(x, 6.0 * scale, width, 30.0 * scale));
            chip.layout_chip();
            x += width + 4.0 * scale;
        }
        let content = x - 4.0 * scale + 10.0 * scale;
        self.strip.setFrame(rect(0.0, 0.0, content.max(scroll_width), (size.height - 1.0).max(0.0)));
    }

    /// Keeps the selected tab in view when there are more tabs than fit.
    pub fn reveal_selected(&self) {
        let chip = self.chips.borrow().iter().find(|c| c.ivars().selected.get()).cloned();
        if let Some(chip) = chip {
            let frame = chip.frame();
            let margin = 10.0 * self.shown.borrow().1;
            self.strip.scrollRectToVisible(rect(
                frame.origin.x - margin,
                0.0,
                frame.size.width + 2.0 * margin,
                1.0,
            ));
        }
    }

    /// Replaces a tab's title with a text field.
    pub fn begin_rename(&self, id: &str) {
        let chip = self.chips.borrow().iter().find(|c| c.ivars().id == id).cloned();
        let Some(chip) = chip else { return };
        let ivars = chip.ivars();
        let scale = ivars.scale.get();
        let field = NSTextField::textFieldWithString(&ns(&ivars.custom_title), mtm());
        field.setPlaceholderString(Some(&ns("Untitled")));
        field.setBordered(false);
        field.setBezeled(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        // SAFETY: AppKit's weight constant.
        field.setFont(Some(&font(12.0 * scale, unsafe { NSFontWeightRegular })));
        // SAFETY: the delegate lives as long as the tab bar.
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*self.rename))) };
        if let Some(label) = ivars.label.get() {
            label.setHidden(true);
        }
        chip.addSubview(&field);
        *ivars.field.borrow_mut() = Some(field.clone());
        self.layout();
        if let Some(window) = chip.window() {
            window.makeFirstResponder(Some(&field));
        }
    }

    /// Forces the next [`TabBar::show`] to redraw, e.g. after a rename.
    pub fn invalidate(&self) {
        self.shown.borrow_mut().1 = 0.0;
    }
}

fn selected(tabs: &[TabInfo]) -> Option<&str> {
    tabs.iter().find(|t| t.selected).map(|t| t.id.as_str())
}
