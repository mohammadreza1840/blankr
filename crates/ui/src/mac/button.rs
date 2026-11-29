//! A borderless button showing a symbol or short text, with a small springy press: it dips
//! and softens while held, then bounces back. Reduce Motion keeps the fade only.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSBezierPath, NSColor, NSEvent, NSFont, NSFontWeight, NSImageScaling,
    NSImageView, NSTextAlignment, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSRect, NSSize, NSValue};
use objc2_quartz_core::{
    CABasicAnimation, CAMediaTiming, CAPropertyAnimation, CASpringAnimation, CATransaction, CATransform3D,
    CATransition, NSValueCATransform3DAdditions,
};

use super::{label, ns, symbol};

/// How a button looks at rest and when switched on.
#[derive(Clone)]
pub struct Style {
    pub tint: Retained<NSColor>,
    /// Background and tint while active; the background is the tint at 12%.
    pub active_tint: Retained<NSColor>,
    /// Corner radius of the active background.
    pub radius: f64,
}

impl Style {
    /// Secondary-colored, turning accent-colored when active.
    pub fn tool(scale: f64) -> Style {
        Style { tint: NSColor::secondaryLabelColor(), active_tint: NSColor::controlAccentColor(), radius: 5.0 * scale }
    }
}

type Action = Rc<dyn Fn()>;

#[derive(Default)]
pub struct Ivars {
    style: RefCell<Option<Style>>,
    image: OnceCell<Retained<NSImageView>>,
    text: OnceCell<Retained<NSTextField>>,
    action: RefCell<Option<Action>>,
    active: Cell<bool>,
    framed: Cell<bool>,
    disabled: Cell<bool>,
    pressed: Cell<bool>,
}

define_class!(
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrIconButton"]
    #[ivars = Ivars]
    pub struct IconButton;

    impl IconButton {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let ivars = self.ivars();
            let bounds = self.bounds();
            if ivars.framed.get() {
                let inner = super::rect(0.5, 0.5, bounds.size.width - 1.0, bounds.size.height - 1.0);
                super::separator().setStroke();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inner, 6.0, 6.0).stroke();
            }
            if ivars.active.get()
                && let Some(style) = ivars.style.borrow().as_ref()
            {
                style.active_tint.colorWithAlphaComponent(0.12).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, style.radius, style.radius).fill();
            }
            if ivars.pressed.get() {
                NSColor::labelColor().colorWithAlphaComponent(0.09).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, 6.0, 6.0).fill();
            }
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: forwarding to NSView.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.arrange();
        }

        // Clicks on the symbol belong to the button.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: objc2_foundation::NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: forwarding to NSView.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.map(|_| self.retain().into_super())
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.set_pressed(true);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.set_pressed(self.contains(event));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.set_pressed(false);
            if self.contains(event) {
                self.perform();
            }
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            self.perform();
            !self.ivars().disabled.get()
        }
    }
);

impl IconButton {
    pub fn new(style: Style, help: &str, action: impl Fn() + 'static) -> Retained<IconButton> {
        let this = IconButton::alloc(super::mtm()).set_ivars(Ivars::default());
        // SAFETY: NSView's designated initializer.
        let this: Retained<IconButton> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        *this.ivars().style.borrow_mut() = Some(style);
        *this.ivars().action.borrow_mut() = Some(Rc::new(action));
        this.setWantsLayer(true);
        this.setAccessibilityElement(true);
        // SAFETY: AppKit's role constant.
        this.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
        this.set_help(help);
        this
    }

    /// The tooltip, also read by VoiceOver.
    pub fn set_help(&self, help: &str) {
        let text = (!help.is_empty()).then(|| ns(help));
        self.setToolTip(text.as_deref());
        self.setAccessibilityLabel(text.as_deref());
    }

    pub fn set_symbol(&self, name: &str, size: f64, weight: NSFontWeight) {
        let view = self.ivars().image.get_or_init(|| {
            let view = NSImageView::new(super::mtm());
            view.setImageScaling(NSImageScaling::ScaleNone);
            self.addSubview(&view);
            view
        });
        view.setImage(symbol(name, size, weight).as_deref());
        self.apply_tint();
        self.arrange();
    }

    pub fn set_text(&self, text: &str, font: &NSFont, color: &NSColor) {
        let view = self.ivars().text.get_or_init(|| {
            let view = label("", font, color);
            view.setAlignment(NSTextAlignment::Center);
            self.addSubview(&view);
            view
        });
        view.setStringValue(&ns(text));
        view.setFont(Some(font));
        view.setTextColor(Some(color));
        self.arrange();
    }

    pub fn set_active(&self, active: bool) {
        if self.ivars().active.replace(active) == active {
            return;
        }
        // Turning a style on or off fades rather than snapping.
        if self.window().is_some()
            && let Some(layer) = self.layer()
        {
            let fade = CATransition::new();
            fade.setDuration(0.18);
            layer.addAnimation_forKey(&fade, Some(&ns("active")));
        }
        self.apply_tint();
        self.setNeedsDisplay(true);
    }

    /// Draws a hairline around the button, like a key cap.
    pub fn set_framed(&self) {
        self.ivars().framed.set(true);
        self.setNeedsDisplay(true);
    }

    pub fn set_disabled(&self, disabled: bool) {
        self.ivars().disabled.set(disabled);
        self.setAlphaValue(if disabled { 0.35 } else { 1.0 });
        self.setAccessibilityEnabled(!disabled);
    }

    pub fn perform(&self) {
        if self.ivars().disabled.get() {
            return;
        }
        // The action may remove this button, so hold it separately.
        let action = self.ivars().action.borrow().clone();
        if let Some(action) = action {
            action();
        }
    }

    fn apply_tint(&self) {
        if let (Some(view), Some(style)) = (self.ivars().image.get(), self.ivars().style.borrow().as_ref()) {
            let tint = if self.ivars().active.get() { &style.active_tint } else { &style.tint };
            view.setContentTintColor(Some(tint));
        }
    }

    fn arrange(&self) {
        let bounds = self.bounds();
        if let Some(image) = self.ivars().image.get() {
            image.setFrame(bounds);
        }
        if let Some(text) = self.ivars().text.get() {
            let height = text.fittingSize().height;
            text.setFrame(super::rect(0.0, ((bounds.size.height - height) / 2.0).round(), bounds.size.width, height));
        }
    }

    fn contains(&self, event: &NSEvent) -> bool {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let size = self.bounds().size;
        point.x >= 0.0 && point.y >= 0.0 && point.x <= size.width && point.y <= size.height
    }

    fn set_pressed(&self, pressed: bool) {
        let pressed = pressed && !self.ivars().disabled.get();
        if self.ivars().pressed.replace(pressed) == pressed {
            return;
        }
        self.setAlphaValue(if pressed { 0.8 } else { 1.0 });
        self.setNeedsDisplay(true);
        if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
            return;
        }
        let Some(layer) = self.layer() else { return };
        // Layers scale about their corner here, so shift back toward the center.
        let scale = if pressed { 0.84 } else { 1.0 };
        let size = self.bounds().size;
        let target = CATransform3D {
            m11: scale,
            m12: 0.0,
            m13: 0.0,
            m14: 0.0,
            m21: 0.0,
            m22: scale,
            m23: 0.0,
            m24: 0.0,
            m31: 0.0,
            m32: 0.0,
            m33: 1.0,
            m34: 0.0,
            m41: size.width * (1.0 - scale) / 2.0,
            m42: size.height * (1.0 - scale) / 2.0,
            m43: 0.0,
            m44: 1.0,
        };
        let from = layer.transform();
        let key = ns("transform");
        let animation: Retained<CABasicAnimation> = if pressed {
            let a = CABasicAnimation::animationWithKeyPath(Some(&key));
            a.setDuration(0.08);
            a
        } else {
            // A spring with a 0.32 s response and half damping.
            let spring = CASpringAnimation::animationWithKeyPath(Some(&key));
            let stiffness = (std::f64::consts::TAU / 0.32).powi(2);
            spring.setMass(1.0);
            spring.setStiffness(stiffness);
            spring.setDamping(stiffness.sqrt());
            spring.setDuration(spring.settlingDuration());
            Retained::into_super(spring)
        };
        let value = |t: CATransform3D| -> Retained<AnyObject> {
            // SAFETY: wrapping a transform in an NSValue.
            let v: Retained<NSValue> = unsafe { NSValue::valueWithCATransform3D(t) };
            Retained::into_super(Retained::into_super(v))
        };
        // SAFETY: both values are NSValues holding transforms, matching the key path.
        unsafe {
            animation.setFromValue(Some(&value(from)));
            animation.setToValue(Some(&value(target)));
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        layer.setTransform(target);
        let animation: Retained<CAPropertyAnimation> = Retained::into_super(animation);
        layer.addAnimation_forKey(&animation, Some(&ns("press")));
        CATransaction::commit();
    }
}
