//! Picks a comfortable base zoom for whichever display the window is on, and keeps the
//! window sensibly sized when it moves between displays. The user's own zoom multiplies on
//! top of this.

use std::cell::{Cell, RefCell};

use blankr_core::zoom::comfortable_factor;
use blankr_ui::mac::{Prefs, mtm, ns, rect, timer};
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSScreen, NSWindow, NSWindowStyleMask};
use objc2_core_graphics::{CGDisplayIsBuiltin, CGDisplayScreenSize};
use objc2_foundation::{NSNumber, NSRect, NSSize, NSTimer};

/// v2: the opening size changed to a square, so apply it once more for existing users.
const DID_SIZE: &str = "didSizeWindowForDisplay.v2";

pub struct Display {
    factor: Cell<f64>,
    last_visible: Cell<Option<NSRect>>,
    pending: RefCell<Option<Retained<NSTimer>>>,
}

fn factor_for(screen: &NSScreen) -> f64 {
    let number = screen
        .deviceDescription()
        .objectForKey(&ns("NSScreenNumber"))
        .and_then(|v| v.downcast::<NSNumber>().ok());
    let Some(number) = number else { return 1.0 };
    let id = number.unsignedIntValue();
    let millimeters = CGDisplayScreenSize(id);
    comfortable_factor(screen.frame().size.width, millimeters.width, CGDisplayIsBuiltin(id))
}

impl Display {
    /// Sizes the window on first launch and reads the starting factor.
    pub fn new(window: &NSWindow, prefs: &Prefs) -> Display {
        let display = Display { factor: Cell::new(1.0), last_visible: Cell::new(None), pending: RefCell::new(None) };
        let Some(screen) = window.screen().or_else(|| NSScreen::mainScreen(mtm())) else { return display };
        if prefs.bool(DID_SIZE) != Some(true) {
            // First launch: a square sized to the display (75% of its shorter side).
            let visible = screen.visibleFrame();
            let side = (visible.size.width.min(visible.size.height) * 0.75).round().max(600.0);
            window.setFrame_display(rect(0.0, 0.0, side, side), false);
            window.center();
            prefs.set_bool(DID_SIZE, true);
        }
        display.last_visible.set(Some(screen.visibleFrame()));
        display.factor.set(factor_for(&screen));
        fit(window, &screen);
        display
    }

    pub fn factor(&self) -> f64 {
        self.factor.get()
    }

    /// The window moved to another display. The screen flips mid-drag, so wait for the
    /// drag to end before resizing.
    pub fn screen_changed(&self) {
        if let Some(old) = self.pending.borrow_mut().take() {
            old.invalidate();
        }
        *self.pending.borrow_mut() = Some(timer(0.15, true, || {
            if NSEvent::pressedMouseButtons() == 0 {
                super::with(|app| app.adapt_to_screen(true));
            }
        }));
    }

    /// Applies the current display, after a drag or when displays changed.
    pub fn adapt(&self, window: &NSWindow, proportionally: bool) {
        if let Some(pending) = self.pending.borrow_mut().take() {
            pending.invalidate();
        }
        let Some(screen) = window.screen() else { return };
        let visible = screen.visibleFrame();
        self.factor.set(factor_for(&screen));
        let full_screen = window.styleMask().contains(NSWindowStyleMask::FullScreen);
        if proportionally
            && !full_screen
            && let Some(old) = self.last_visible.get()
            && old != visible
        {
            // Keep the window the same share of the screen it had on the old display.
            let mut frame = window.frame();
            let width = frame.size.width * visible.size.width / old.size.width;
            let height = frame.size.height * visible.size.height / old.size.height;
            frame.origin.x += (frame.size.width - width) / 2.0;
            frame.origin.y += (frame.size.height - height) / 2.0;
            frame.size = NSSize::new(width, height);
            window.setFrame_display_animate(frame, true, true);
        }
        self.last_visible.set(Some(visible));
        fit(window, &screen);
    }
}

/// Never let the window be bigger than, or hang off, the display it is on.
fn fit(window: &NSWindow, screen: &NSScreen) {
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return;
    }
    let visible = screen.visibleFrame();
    let mut frame = window.frame();
    let minimum = window.minSize();
    frame.size.width = frame.size.width.max(minimum.width).min(visible.size.width);
    frame.size.height = frame.size.height.max(minimum.height).min(visible.size.height);
    let max_x = visible.origin.x + visible.size.width - frame.size.width;
    let max_y = visible.origin.y + visible.size.height - frame.size.height;
    frame.origin.x = frame.origin.x.max(visible.origin.x).min(max_x);
    frame.origin.y = frame.origin.y.max(visible.origin.y).min(max_y);
    if frame != window.frame() {
        window.setFrame_display_animate(frame, true, true);
    }
}
