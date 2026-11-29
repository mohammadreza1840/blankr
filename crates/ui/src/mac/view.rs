//! A plain container view: top-left origin, an optional fill and hairline edges, and a
//! layout callback run whenever it is resized.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBezierPath, NSColor, NSCompositingOperation, NSRectFillUsingOperation, NSView};
use objc2_foundation::{NSRect, NSSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
}

type Layout = Rc<dyn Fn(&Backdrop)>;

#[derive(Default)]
pub struct Ivars {
    fill: OnceCell<Retained<NSColor>>,
    edges: RefCell<Vec<Edge>>,
    layout: RefCell<Option<Layout>>,
    /// The corner radius of a hairline drawn around the view.
    outline: OnceCell<f64>,
}

define_class!(
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrBackdrop"]
    #[ivars = Ivars]
    pub struct Backdrop;

    impl Backdrop {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            if let Some(fill) = self.ivars().fill.get() {
                fill.setFill();
                NSRectFillUsingOperation(dirty, NSCompositingOperation::SourceOver);
            }
            if let Some(&radius) = self.ivars().outline.get() {
                let bounds = self.bounds();
                let inner = crate::mac::rect(0.5, 0.5, bounds.size.width - 1.0, bounds.size.height - 1.0);
                crate::mac::separator().setStroke();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inner, radius, radius).stroke();
            }
            let edges = self.ivars().edges.borrow();
            if edges.is_empty() {
                return;
            }
            crate::mac::separator().setFill();
            let bounds = self.bounds();
            for edge in edges.iter() {
                let line = match edge {
                    Edge::Top => crate::mac::rect(0.0, 0.0, bounds.size.width, 1.0),
                    Edge::Bottom => crate::mac::rect(0.0, bounds.size.height - 1.0, bounds.size.width, 1.0),
                    Edge::Left => crate::mac::rect(0.0, 0.0, 1.0, bounds.size.height),
                };
                NSRectFillUsingOperation(line, NSCompositingOperation::SourceOver);
            }
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: forwarding to NSView.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.relayout();
        }
    }
);

impl Backdrop {
    pub fn new(fill: Option<Retained<NSColor>>, edges: &[Edge]) -> Retained<Backdrop> {
        let this = Backdrop::alloc(crate::mac::mtm()).set_ivars(Ivars::default());
        // SAFETY: NSView's designated initializer.
        let this: Retained<Backdrop> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        if let Some(fill) = fill {
            let _ = this.ivars().fill.set(fill);
        }
        *this.ivars().edges.borrow_mut() = edges.to_vec();
        // Content may not draw over neighbouring chrome.
        this.setClipsToBounds(true);
        this
    }

    /// Frames the view with a rounded hairline.
    pub fn outline(&self, radius: f64) {
        let _ = self.ivars().outline.set(radius);
        self.setNeedsDisplay(true);
    }

    pub fn on_layout(&self, layout: impl Fn(&Backdrop) + 'static) {
        *self.ivars().layout.borrow_mut() = Some(Rc::new(layout));
        self.relayout();
    }

    /// Repositions the subviews now.
    pub fn relayout(&self) {
        let layout = self.ivars().layout.borrow().clone();
        if let Some(layout) = layout {
            layout(self);
        }
        self.setNeedsDisplay(true);
    }
}
