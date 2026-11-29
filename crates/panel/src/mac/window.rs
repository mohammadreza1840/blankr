//! The floating panel under the menu bar icon. It takes the keyboard without bringing
//! Blankr. forward, so the app you were in stays active and can receive a paste. It stays
//! open, above other windows and on every desktop, until it is closed.

use blankr_ui::mac::{Backdrop, Edge, IconButton, Style, chrome, mtm, ns, rect};
use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEventModifierFlags, NSFontWeightRegular,
    NSMenu, NSMenuItem, NSPanel, NSScreen, NSSegmentSwitchTracking, NSSegmentedControl, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow,
    NSWindowAnimationBehavior, NSWindowButton, NSWindowCollectionBehavior, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize};

use super::Delegate;
use super::app::Page;
use super::pasteboard::quiet;

pub const WIDTH: f64 = 380.0;
pub const HEIGHT: f64 = 500.0;
const HEADER: f64 = 44.0;
/// Above ordinary windows and full-screen apps, like a menu.
const LEVEL: isize = 25;

define_class!(
    // SAFETY: NSPanel allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrPanelWindow"]
    pub struct Panel;

    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

pub struct PanelWindow {
    panel: Retained<Panel>,
    tabs: Retained<NSSegmentedControl>,
    gear: Retained<IconButton>,
    pages: [Retained<NSView>; 4],
    /// The window's own color, thinned to let the blurred background through.
    tint: Retained<Backdrop>,
}

fn index(page: Page) -> usize {
    match page {
        Page::Notes => 0,
        Page::Clipboard => 1,
        Page::Other => 2,
        Page::Settings => 3,
    }
}

impl PanelWindow {
    pub fn new(delegate: &Delegate, pages: [&NSView; 4]) -> PanelWindow {
        let frame = rect(0.0, 0.0, WIDTH, HEIGHT);
        let style =
            NSWindowStyleMask::Titled | NSWindowStyleMask::FullSizeContentView | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: NSPanel's designated initializer.
        let panel: Retained<Panel> = unsafe {
            msg_send![
                Panel::alloc(mtm()),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: true,
            ]
        };
        panel.setTitle(&ns("Blankr."));
        panel.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        panel.setTitlebarAppearsTransparent(true);
        for button in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
            if let Some(button) = panel.standardWindowButton(button) {
                button.setHidden(true);
            }
        }
        panel.setLevel(if quiet() { 0 } else { LEVEL });
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        // SAFETY: the window is kept for the life of the program.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setMovable(false);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::UtilityWindow);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setDelegate(Some(ProtocolObject::from_ref(delegate)));

        // From back to front: a blur of whatever is behind the panel, the panel's color,
        // and the controls.
        let blur = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm()), frame);
        blur.setMaterial(NSVisualEffectMaterial::Popover);
        blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        // Blurred also while another app is active, which is always.
        blur.setState(NSVisualEffectState::Active);
        let tint = Backdrop::new(Some(chrome()), &[]);
        tint.setFrame(frame);
        tint.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        blur.addSubview(&tint);
        let root = Backdrop::new(None, &[]);
        root.setFrame(frame);
        root.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        blur.addSubview(&root);
        let header = Backdrop::new(None, &[Edge::Bottom]);
        let labels = NSArray::from_retained_slice(&[ns("Quick Notes"), ns("Clipboard"), ns("Other")]);
        // SAFETY: the delegate implements the action and outlives the control.
        let tabs = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &labels,
                NSSegmentSwitchTracking::SelectOne,
                Some(delegate),
                Some(sel!(blankrTabChosen:)),
                mtm(),
            )
        };
        let gear = IconButton::new(Style::tool(1.0), "Settings", || {
            super::with(|app| app.toggle_settings());
        });
        // SAFETY: AppKit's weight constant.
        gear.set_symbol("gearshape", 14.0, unsafe { NSFontWeightRegular });
        header.addSubview(&tabs);
        header.addSubview(&gear);
        header.setFrame(rect(0.0, 0.0, WIDTH, HEADER));
        let size = tabs.fittingSize();
        tabs.setFrame(rect(
            ((WIDTH - size.width) / 2.0).round(),
            ((HEADER - size.height) / 2.0).round(),
            size.width,
            size.height,
        ));
        gear.setFrame(rect(WIDTH - 36.0, 9.0, 26.0, 26.0));
        root.addSubview(&header);

        let pages = pages.map(|page| {
            page.setFrame(rect(0.0, HEADER, WIDTH, HEIGHT - HEADER));
            page.setHidden(true);
            root.addSubview(page);
            objc2::Message::retain(page)
        });
        panel.setContentView(Some(&blur));
        PanelWindow { panel, tabs, gear, pages, tint }
    }

    pub fn set_background_opacity(&self, opacity: f64) {
        self.tint.setAlphaValue(opacity);
    }

    pub fn show_page(&self, page: Page) {
        for (i, view) in self.pages.iter().enumerate() {
            view.setHidden(i != index(page));
        }
        self.tabs.setSelectedSegment(match page {
            Page::Notes => 0,
            Page::Clipboard => 1,
            Page::Other => 2,
            Page::Settings => -1,
        });
        self.gear.set_active(page == Page::Settings);
    }

    #[cfg(feature = "test-hooks")]
    pub fn window(&self) -> &NSWindow {
        &self.panel
    }

    pub fn selected_tab(&self) -> isize {
        self.tabs.selectedSegment()
    }

    pub fn visible(&self) -> bool {
        self.panel.isVisible()
    }

    pub fn is(&self, window: &NSWindow) -> bool {
        std::ptr::eq(window, &***self.panel)
    }

    /// Centers the panel under the menu bar icon, kept on that screen.
    pub fn place_below(&self, anchor: NSRect) {
        let middle = NSPoint::new(anchor.origin.x + anchor.size.width / 2.0, anchor.origin.y);
        let screens = NSScreen::screens(mtm());
        let screen = screens
            .iter()
            .find(|s| {
                let f = s.frame();
                middle.x >= f.origin.x && middle.x <= f.origin.x + f.size.width && anchor.size.width > 0.0
            })
            .or_else(|| NSScreen::mainScreen(mtm()));
        let Some(screen) = screen else { return };
        let area = screen.visibleFrame();
        let right = area.origin.x + area.size.width - WIDTH - 8.0;
        let x = if anchor.size.width > 0.0 { middle.x - WIDTH / 2.0 } else { right };
        let x = x.clamp(area.origin.x + 8.0, right.max(area.origin.x + 8.0)).round();
        let top = area.origin.y + area.size.height - 6.0;
        let height = HEIGHT.min(area.size.height - 12.0);
        self.panel.setFrame_display(NSRect::new(NSPoint::new(x, top - height), NSSize::new(WIDTH, height)), true);
    }

    pub fn show(&self) {
        if quiet() {
            // Tests look at the panel without disturbing whoever is using the computer.
            self.panel.orderBack(None);
        } else {
            self.panel.orderFrontRegardless();
            self.panel.makeKeyWindow();
        }
    }

    pub fn take_keyboard(&self) {
        if !quiet() && self.visible() {
            self.panel.makeKeyAndOrderFront(None);
        }
    }

    pub fn hide(&self) {
        self.panel.orderOut(None);
    }

    pub fn has_keyboard(&self) -> bool {
        self.panel.isKeyWindow()
    }

    /// Hands typing back to the app in front while the panel stays on screen.
    pub fn give_back_keyboard(&self) {
        if !self.has_keyboard() {
            return;
        }
        let animation = self.panel.animationBehavior();
        self.panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        // Leaving the screen is what makes macOS return the keyboard.
        self.panel.orderOut(None);
        self.panel.orderFrontRegardless();
        self.panel.setAnimationBehavior(animation);
    }
}

/// The usual editing shortcuts (⌘C, ⌘V, ⌘Z…) work through a menu, even though a menu
/// bar helper never shows one.
pub fn menu_bar_edit_commands() {
    let menu = |title: &str| NSMenu::initWithTitle(NSMenu::alloc(mtm()), &ns(title));
    let bar = menu("");
    let edit = menu("Edit");
    let item = |title: &str, action: Sel, key: &str, modifiers: NSEventModifierFlags| {
        // SAFETY: every action here takes one object argument.
        let item = unsafe { edit.addItemWithTitle_action_keyEquivalent(&ns(title), Some(action), &ns(key)) };
        item.setKeyEquivalentModifierMask(modifiers);
    };
    let command = NSEventModifierFlags::Command;
    item("Undo", sel!(undo:), "z", command);
    item("Redo", sel!(redo:), "z", command | NSEventModifierFlags::Shift);
    item("Cut", sel!(cut:), "x", command);
    item("Copy", sel!(copy:), "c", command);
    item("Paste", sel!(paste:), "v", command);
    item("Select All", sel!(selectAll:), "a", command);
    let holder = NSMenuItem::new(mtm());
    holder.setSubmenu(Some(&edit));
    bar.addItem(&holder);
    NSApplication::sharedApplication(mtm()).setMainMenu(Some(&bar));
}
