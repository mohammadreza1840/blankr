//! Closing the panel when another menu bar item is used. Everything else — switching
//! windows, apps or desktops — leaves it open.

use std::cell::RefCell;
use std::ptr::NonNull;

use blankr_ui::mac::mtm;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSScreen, NSStatusBar};
use objc2_foundation::{NSPoint, NSRect};

/// Watches for clicks made in other programs, only while the panel is open. Watching
/// mouse buttons needs no permission and changes nothing about where the click goes.
#[derive(Default)]
pub struct Watcher(RefCell<Option<Retained<AnyObject>>>);

impl Watcher {
    pub fn start(&self, clicked: impl Fn(NSPoint) + 'static) {
        if self.0.borrow().is_some() {
            return;
        }
        let block = RcBlock::new(move |_: NonNull<NSEvent>| clicked(NSEvent::mouseLocation()));
        let buttons = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        *self.0.borrow_mut() = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(buttons, &block);
    }

    pub fn stop(&self) {
        if let Some(monitor) = self.0.borrow_mut().take() {
            // SAFETY: the object AppKit returned when watching began, removed once.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// Whether a point is in the menu bar of some screen.
pub fn in_menu_bar(point: NSPoint) -> bool {
    let screens = NSScreen::screens(mtm());
    let thickness = NSStatusBar::systemStatusBar().thickness();
    screens.iter().enumerate().any(|(index, screen)| {
        // Without separate spaces, only the main screen has a menu bar.
        let may_have_one = index == 0 || NSScreen::screensHaveSeparateSpaces(mtm());
        let (frame, visible) = (screen.frame(), screen.visibleFrame());
        let taken = top(frame) - top(visible);
        // A hidden menu bar takes no room until the pointer calls for it.
        let height = if taken > 0.0 { taken } else { thickness.max(screen.safeAreaInsets().top) };
        may_have_one && in_strip(point, frame, height)
    })
}

fn top(area: NSRect) -> f64 {
    area.origin.y + area.size.height
}

/// Whether `point` is within `height` of the top of `frame`. Screen coordinates grow
/// upwards, and the very top row is `top(frame)` itself.
fn in_strip(point: NSPoint, frame: NSRect, height: f64) -> bool {
    point.x >= frame.origin.x
        && point.x < frame.origin.x + frame.size.width
        && point.y <= top(frame)
        && point.y >= top(frame) - height
}

pub fn within(point: NSPoint, area: NSRect) -> bool {
    point.x >= area.origin.x
        && point.x <= area.origin.x + area.size.width
        && point.y >= area.origin.y
        && point.y <= top(area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blankr_ui::mac::rect;

    #[test]
    fn only_the_top_strip_counts() {
        let screen = rect(0.0, 0.0, 1470.0, 956.0);
        assert!(in_strip(NSPoint::new(900.0, 956.0), screen, 32.0));
        assert!(in_strip(NSPoint::new(900.0, 925.0), screen, 32.0));
        assert!(!in_strip(NSPoint::new(900.0, 900.0), screen, 32.0));
        // A screen to the left, at another height.
        let other = rect(-1920.0, -120.0, 1920.0, 1080.0);
        assert!(in_strip(NSPoint::new(-10.0, 950.0), other, 24.0));
        assert!(!in_strip(NSPoint::new(10.0, 950.0), other, 24.0));
    }

    #[test]
    fn the_icon_is_told_apart_from_its_neighbors() {
        let icon = rect(1000.0, 924.0, 30.0, 32.0);
        assert!(within(NSPoint::new(1015.0, 940.0), icon));
        assert!(!within(NSPoint::new(1040.0, 940.0), icon));
    }
}
