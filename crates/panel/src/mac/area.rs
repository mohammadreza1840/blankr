//! Choosing part of a screen to record: the screen dims, a rectangle is dragged, and
//! Return or the Record button starts. Like the panel, it never appears in the video.

use std::cell::{Cell, OnceCell, RefCell};

use blankr_recorder::{SMALLEST, text};
use blankr_ui::mac::{IconButton, Style, font, mtm, ns, rect};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSBezierPath, NSColor, NSCompositingOperation, NSCursor, NSEvent, NSFontAttributeName,
    NSFontWeightMedium, NSFontWeightSemibold, NSForegroundColorAttributeName, NSPanel, NSRectFillUsingOperation,
    NSScreen, NSStringDrawing, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

use super::pasteboard::quiet;

/// Above the Dock and the menu bar.
const LEVEL: isize = 1000;
const BAR: NSSize = NSSize::new(216.0, 44.0);

type Done = Box<dyn FnOnce(Option<(NSPoint, NSPoint)>)>;

#[derive(Default)]
pub struct Ivars {
    from: Cell<NSPoint>,
    to: Cell<NSPoint>,
    chosen: Cell<bool>,
    /// Points to the screen's pixels.
    scale: Cell<f64>,
    bar: OnceCell<Retained<Dark>>,
    done: RefCell<Option<Done>>,
}

define_class!(
    // SAFETY: NSPanel allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrAreaWindow"]
    struct Overlay;

    impl Overlay {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

define_class!(
    /// A dark rounded plate under the overlay's buttons.
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrDarkPlate"]
    pub struct Dark;

    impl Dark {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            plate(self.bounds());
        }

        // Clicks between the buttons don't start a new selection.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}
    }
);

fn plate(area: NSRect) {
    NSColor::colorWithSRGBRed_green_blue_alpha(0.1, 0.1, 0.11, 0.92).setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(area, 10.0, 10.0).fill();
}

define_class!(
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrAreaView"]
    #[ivars = Ivars]
    struct Selection;

    impl Selection {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::crosshairCursor());
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let at = self.point(event);
            self.ivars().from.set(at);
            self.ivars().to.set(at);
            self.ivars().chosen.set(false);
            self.show_bar();
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.ivars().to.set(self.point(event));
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.ivars().to.set(self.point(event));
            self.settle();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            match event.keyCode() {
                36 | 76 => self.confirm(),
                53 => self.finish(None),
                _ => {}
            }
        }
    }
);

impl Selection {
    fn point(&self, event: &NSEvent) -> NSPoint {
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        let size = self.bounds().size;
        NSPoint::new(at.x.clamp(0.0, size.width), at.y.clamp(0.0, size.height))
    }

    fn selected(&self) -> NSRect {
        let (a, b) = (self.ivars().from.get(), self.ivars().to.get());
        rect(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs())
    }

    /// The pointer was let go: keep the area if it is large enough to record.
    fn settle(&self) {
        let (area, scale) = (self.selected(), self.ivars().scale.get());
        let enough = f64::from(SMALLEST);
        self.ivars().chosen.set(area.size.width * scale >= enough && area.size.height * scale >= enough);
        self.show_bar();
    }

    fn show_bar(&self) {
        let chosen = self.ivars().chosen.get();
        if let Some(bar) = self.ivars().bar.get() {
            if chosen {
                let (area, screen) = (self.selected(), self.bounds().size);
                let x =
                    (area.origin.x + (area.size.width - BAR.width) / 2.0).clamp(8.0, screen.width - BAR.width - 8.0);
                let below = area.origin.y + area.size.height + 10.0;
                // Inside the area when there is no room under it.
                let y = if below + BAR.height + 8.0 > screen.height {
                    area.origin.y + area.size.height - BAR.height - 10.0
                } else {
                    below
                };
                bar.setFrameOrigin(NSPoint::new(x.round(), y.max(8.0).round()));
            }
            bar.setHidden(!chosen);
        }
        self.setNeedsDisplay(true);
    }

    fn confirm(&self) {
        if self.ivars().chosen.get() {
            self.finish(Some((self.ivars().from.get(), self.ivars().to.get())));
        }
    }

    fn finish(&self, corners: Option<(NSPoint, NSPoint)>) {
        let done = self.ivars().done.borrow_mut().take();
        if let Some(done) = done {
            // Afterwards: finishing closes the window this event came from.
            blankr_ui::mac::after(0.0, move || done(corners));
        }
    }

    fn draw(&self) {
        let bounds = self.bounds();
        NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.38).setFill();
        NSRectFillUsingOperation(bounds, NSCompositingOperation::Copy);
        let area = self.selected();
        if area.size.width < 1.0 || area.size.height < 1.0 {
            caption(text::DRAG_HINT_MAC, NSPoint::new(bounds.size.width / 2.0, 80.0));
            return;
        }
        // Not quite clear, so that the pointer keeps belonging to this window.
        NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.01).setFill();
        NSRectFillUsingOperation(area, NSCompositingOperation::Copy);
        NSColor::whiteColor().setStroke();
        let edge = rect(area.origin.x - 0.75, area.origin.y - 0.75, area.size.width + 1.5, area.size.height + 1.5);
        let path = NSBezierPath::bezierPathWithRect(edge);
        path.setLineWidth(1.5);
        path.stroke();
        let scale = self.ivars().scale.get();
        let (width, height) =
            blankr_recorder::video_size((area.size.width * scale) as u32, (area.size.height * scale) as u32);
        let above = if area.origin.y > 34.0 { area.origin.y - 16.0 } else { area.origin.y + 18.0 };
        caption(&format!("{width} \u{d7} {height}"), NSPoint::new(area.origin.x + area.size.width / 2.0, above));
    }
}

/// White text on a dark plate, centred at `middle`.
fn caption(words: &str, middle: NSPoint) {
    let words: Retained<NSString> = ns(words);
    // SAFETY: AppKit's weight constant and attribute names, with values of their types.
    unsafe {
        let face = font(13.0, NSFontWeightMedium);
        let white = NSColor::whiteColor();
        let values: [&AnyObject; 2] = [&face, &white];
        let attributes = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &values);
        let size = words.sizeWithAttributes(Some(&attributes));
        let origin = NSPoint::new((middle.x - size.width / 2.0).round(), (middle.y - size.height / 2.0).round());
        plate(rect(origin.x - 12.0, origin.y - 6.0, size.width + 24.0, size.height + 12.0));
        words.drawAtPoint_withAttributes(origin, Some(&attributes));
    }
}

/// An open area picker; dropping it removes the overlay.
pub struct Picker {
    window: Retained<Overlay>,
    #[cfg(feature = "test-hooks")]
    view: Retained<Selection>,
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.window.orderOut(None);
    }
}

impl Picker {
    /// Covers `screen`, whose own pixels are `scale` to a point. `done` receives two
    /// corners in points from the top left, or nothing if cancelled.
    pub fn open(screen: &NSScreen, scale: f64, done: impl FnOnce(Option<(NSPoint, NSPoint)>) + 'static) -> Picker {
        let frame = screen.frame();
        // SAFETY: NSPanel's designated initializer.
        let window: Retained<Overlay> = unsafe {
            msg_send![
                Overlay::alloc(mtm()),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        // SAFETY: the window is released with this value.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setHidesOnDeactivate(false);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );

        let this = Selection::alloc(mtm()).set_ivars(Ivars::default());
        // SAFETY: NSView's designated initializer.
        let view: Retained<Selection> =
            unsafe { msg_send![super(this), initWithFrame: rect(0.0, 0.0, frame.size.width, frame.size.height)] };
        view.ivars().scale.set(scale);
        *view.ivars().done.borrow_mut() = Some(Box::new(done));
        let bar = buttons(&view);
        bar.setHidden(true);
        view.addSubview(&bar);
        let _ = view.ivars().bar.set(bar);
        window.setContentView(Some(&view));

        if quiet() {
            // Tests look at the overlay without disturbing whoever is using the computer.
            window.setFrameOrigin(NSPoint::new(frame.origin.x + frame.size.width - 1.0, frame.origin.y));
            window.orderBack(None);
        } else {
            window.setLevel(LEVEL);
            window.makeKeyAndOrderFront(None);
            window.makeFirstResponder(Some(&view));
        }
        Picker {
            window,
            #[cfg(feature = "test-hooks")]
            view,
        }
    }

    /// Drags from one corner to another and confirms, as a test would with the pointer.
    #[cfg(feature = "test-hooks")]
    pub fn test_drag(&self, from: NSPoint, to: NSPoint) {
        self.view.ivars().from.set(from);
        self.view.ivars().to.set(to);
        self.view.settle();
    }

    #[cfg(feature = "test-hooks")]
    pub fn test_confirm(&self) {
        self.view.confirm();
    }

    #[cfg(feature = "test-hooks")]
    pub fn view(&self) -> &NSView {
        &self.view
    }
}

fn buttons(view: &Retained<Selection>) -> Retained<Dark> {
    // SAFETY: NSView's designated initializer.
    let bar: Retained<Dark> =
        unsafe { msg_send![Dark::alloc(mtm()), initWithFrame: rect(0.0, 0.0, BAR.width, BAR.height)] };
    let choice = |title: &str, x: f64, primary: bool, action: fn(&Selection)| {
        // The view is held weakly: it holds this button.
        let view = objc2::rc::Weak::from_retained(view);
        let style = Style { tint: NSColor::whiteColor(), active_tint: NSColor::systemRedColor(), radius: 7.0 };
        let button = IconButton::new(style, title, move || {
            if let Some(view) = view.load() {
                action(&view);
            }
        });
        // SAFETY: AppKit's weight constant.
        let face = font(13.0, unsafe { NSFontWeightSemibold });
        let color = if primary { NSColor::systemRedColor() } else { NSColor::whiteColor() };
        button.set_text(title, &face, &color);
        button.set_active(primary);
        button.setFrame(rect(x, 7.0, 100.0, 30.0));
        bar.addSubview(&button);
    };
    choice(text::CANCEL, 6.0, false, |view| view.finish(None));
    choice(text::RECORD, 110.0, true, Selection::confirm);
    bar
}
