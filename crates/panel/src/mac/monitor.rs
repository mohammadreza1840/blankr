//! The System tab: paints the shapes `blankr-monitor` lays out, and reads the computer
//! only while the tab is in view.

use std::cell::RefCell;

use blankr_monitor::scene::{Align, Item, Rect, Scene, Tone, layout};
use blankr_monitor::{INTERVAL, Monitor};
use blankr_ui::mac::{after, mtm, ns, rect, separator, timer};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityGroupRole, NSBezierPath, NSColor, NSFont, NSFontAttributeName, NSFontWeightRegular,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSLineBreakMode, NSLineCapStyle, NSLineJoinStyle,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSScrollView, NSStringDrawing, NSTextAlignment, NSView,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSTimer};

use super::window::WIDTH;

/// The second reading comes early, so the processor figure doesn't wait a full interval.
const FIRST_READING: f64 = 0.6;

#[derive(Default)]
pub struct Ivars {
    scene: RefCell<Scene>,
}

define_class!(
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrDashboard"]
    #[ivars = Ivars]
    pub struct Dashboard;

    impl Dashboard {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            for item in &self.ivars().scene.borrow().items {
                draw(item, dirty);
            }
        }
    }
);

pub struct SystemView {
    pub view: Retained<NSScrollView>,
    page: Retained<Dashboard>,
    /// Made the first time the tab is opened.
    monitor: RefCell<Option<Monitor>>,
    reading: RefCell<Option<Retained<NSTimer>>>,
}

impl SystemView {
    pub fn new() -> SystemView {
        let view = NSScrollView::new(mtm());
        view.setHasVerticalScroller(true);
        view.setAutohidesScrollers(true);
        view.setDrawsBackground(false);
        let page = Dashboard::alloc(mtm()).set_ivars(Ivars::default());
        // SAFETY: NSView's designated initializer.
        let page: Retained<Dashboard> = unsafe { msg_send![super(page), initWithFrame: rect(0.0, 0.0, WIDTH, 0.0)] };
        page.setAccessibilityElement(true);
        // SAFETY: AppKit's role constant.
        page.setAccessibilityRole(Some(unsafe { NSAccessibilityGroupRole }));
        view.setDocumentView(Some(&page));
        SystemView { view, page, monitor: RefCell::new(None), reading: RefCell::new(None) }
    }

    /// Starts reading, if not already doing so.
    pub fn start(&self) {
        if self.reading.borrow().is_some() {
            return;
        }
        self.read();
        after(FIRST_READING, || {
            super::with(|app| app.read_system());
        });
        let repeating = timer(INTERVAL, true, || {
            super::with(|app| app.read_system());
        });
        // Lets the system group these wake-ups with others to save power.
        repeating.setTolerance(INTERVAL / 4.0);
        *self.reading.borrow_mut() = Some(repeating);
    }

    /// Stops reading altogether.
    pub fn stop(&self) {
        if let Some(reading) = self.reading.borrow_mut().take() {
            reading.invalidate();
            if let Some(monitor) = self.monitor.borrow_mut().as_mut() {
                monitor.pause();
            }
        }
    }

    /// The whole page, including what is scrolled out of sight.
    #[cfg(feature = "test-hooks")]
    pub fn page(&self) -> &NSView {
        &self.page
    }

    /// One reading, shown at once. Does nothing once reading has stopped.
    pub fn read_if_running(&self) {
        if self.reading.borrow().is_some() {
            self.read();
        }
    }

    fn read(&self) {
        let mut slot = self.monitor.borrow_mut();
        let monitor = slot.get_or_insert_with(Monitor::new);
        monitor.sample();
        let show = |width: f64| {
            let scene = layout(&monitor.machine, &monitor.latest, &monitor.history, width);
            self.page.setAccessibilityLabel(Some(&ns(&scene.summary)));
            let size = rect(0.0, 0.0, width, scene.height);
            *self.page.ivars().scene.borrow_mut() = scene;
            if self.page.frame() != size {
                self.page.setFrame(size);
            }
        };
        // A scroll bar that is always shown takes width from the page, and only appears
        // once the page is known to be taller than the panel.
        let room = || Some(self.view.contentSize().width).filter(|w| *w > 0.0).unwrap_or(WIDTH);
        let width = room();
        show(width);
        if room() != width {
            show(room());
        }
        self.page.setNeedsDisplay(true);
        #[cfg(feature = "test-hooks")]
        eprintln!("system reading: {}", self.page.ivars().scene.borrow().summary);
    }
}

fn color(tone: Tone) -> Retained<NSColor> {
    match tone {
        Tone::Text => NSColor::labelColor(),
        Tone::Quiet => NSColor::secondaryLabelColor(),
        Tone::Accent => NSColor::controlAccentColor(),
        Tone::Good => NSColor::systemGreenColor(),
        Tone::Warning => NSColor::systemOrangeColor(),
        Tone::Danger => NSColor::systemRedColor(),
    }
}

fn area(r: Rect) -> NSRect {
    rect(r.x, r.y, r.width, r.height)
}

fn rounded(r: NSRect, radius: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius)
}

fn overlaps(a: NSRect, b: NSRect) -> bool {
    a.origin.y < b.origin.y + b.size.height && b.origin.y < a.origin.y + a.size.height
}

/// The faint groove behind a gauge or bar.
fn track() -> Retained<NSColor> {
    NSColor::labelColor().colorWithAlphaComponent(0.1)
}

fn draw(item: &Item, dirty: NSRect) {
    match item {
        Item::Card(r) => {
            let r = area(*r);
            if !overlaps(r, dirty) {
                return;
            }
            NSColor::labelColor().colorWithAlphaComponent(0.035).setFill();
            rounded(r, 10.0).fill();
            separator().setStroke();
            rounded(rect(r.origin.x + 0.5, r.origin.y + 0.5, r.size.width - 1.0, r.size.height - 1.0), 10.0).stroke();
        }
        Item::Text { at, text, size, strong, tone, align } => {
            if overlaps(area(*at), dirty) {
                draw_text(text, area(*at), *size, *strong, &color(*tone), *align);
            }
        }
        Item::Ring { center, radius, thickness, fraction, tone } => {
            let center = NSPoint::new(center.0, center.1);
            let middle = radius - thickness / 2.0;
            let arc = |sweep: f64, paint: &NSColor| {
                let path = NSBezierPath::bezierPath();
                // From the top. The view is flipped, so this runs clockwise on screen.
                path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                    center,
                    middle,
                    -90.0,
                    -90.0 + sweep,
                    false,
                );
                path.setLineWidth(*thickness);
                path.setLineCapStyle(NSLineCapStyle::Round);
                paint.setStroke();
                path.stroke();
            };
            arc(360.0, &track());
            if *fraction > 0.0 {
                arc(360.0 * fraction.min(1.0), &color(*tone));
            }
        }
        Item::Bar { at, fraction, tone } => {
            let at = area(*at);
            let radius = at.size.height / 2.0;
            track().setFill();
            rounded(at, radius).fill();
            if *fraction > 0.0 {
                let width = (at.size.width * fraction).max(at.size.height);
                color(*tone).setFill();
                rounded(rect(at.origin.x, at.origin.y, width, at.size.height), radius).fill();
            }
        }
        Item::Chart { at, values, capacity, tone } => {
            let at = area(*at);
            let floor = at.origin.y + at.size.height;
            track().setFill();
            NSBezierPath::fillRect(rect(at.origin.x, floor - 1.0, at.size.width, 1.0));
            if values.len() < 2 || *capacity < 2 {
                return;
            }
            let step = at.size.width / (*capacity - 1) as f64;
            let start = at.origin.x + at.size.width - step * (values.len() - 1) as f64;
            let point =
                |i: usize, v: f64| NSPoint::new(start + step * i as f64, floor - 1.0 - v * (at.size.height - 2.0));
            let line = NSBezierPath::bezierPath();
            line.moveToPoint(point(0, values[0]));
            for (i, &value) in values.iter().enumerate().skip(1) {
                line.lineToPoint(point(i, value));
            }
            let under = NSBezierPath::bezierPath();
            under.appendBezierPath(&line);
            under.lineToPoint(NSPoint::new(at.origin.x + at.size.width, floor));
            under.lineToPoint(NSPoint::new(start, floor));
            under.closePath();
            color(*tone).colorWithAlphaComponent(0.14).setFill();
            under.fill();
            line.setLineWidth(1.5);
            line.setLineJoinStyle(NSLineJoinStyle::Round);
            color(*tone).setStroke();
            line.stroke();
        }
    }
}

fn draw_text(text: &str, at: NSRect, size: f64, strong: bool, color: &NSColor, align: Align) {
    // SAFETY: AppKit's weight constants.
    let weight = unsafe { if strong { NSFontWeightSemibold } else { NSFontWeightRegular } };
    // Digits of one width, so changing figures don't shift about.
    let font = NSFont::monospacedDigitSystemFontOfSize_weight(size, weight);
    let style = NSMutableParagraphStyle::new();
    style.setAlignment(match align {
        Align::Left => NSTextAlignment::Left,
        Align::Center => NSTextAlignment::Center,
        Align::Right => NSTextAlignment::Right,
    });
    style.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    // SAFETY: AppKit's attribute names, each with a value of its documented type.
    unsafe {
        let keys = [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName];
        let values: [&AnyObject; 3] = [&font, color, &style];
        let attributes = NSDictionary::from_slices(&keys, &values);
        ns(text).drawInRect_withAttributes(at, Some(&attributes));
    }
}
