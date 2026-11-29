//! What a window stands on: plain black or white, or Liquid Glass tinted the same way.
//! macOS draws the glass itself (a frosted blur before macOS 26), so it costs this
//! program nothing while nothing moves, and a solid window has no glass view at all.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use blankr_core::theme::glass;
use block2::RcBlock;
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSGlassEffectView, NSGlassEffectViewStyle, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowOrderingMode, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{NSNotification, NSOperationQueue};

use super::{Backdrop, base, mtm};

/// Whether macOS has been asked to keep windows solid (Accessibility settings).
pub fn reduce_transparency() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency()
}

/// Calls `handler` when accessibility display settings change.
pub fn on_display_options_changed(handler: impl Fn() + 'static) {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| handler());
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: AppKit's notification name; delivered on the main queue.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        )
    };
    // The observer lives as long as the program.
    std::mem::forget(token);
}

/// Liquid Glass arrived in macOS 26. Check this before naming its class at all.
fn has_liquid_glass() -> bool {
    // So the older look can be tried on a newer Mac.
    if cfg!(feature = "test-hooks") && std::env::var_os("BLANKR_TEST_OLD_GLASS").is_some() {
        return false;
    }
    AnyClass::get(c"NSGlassEffectView").is_some()
}

fn fills_parent() -> NSAutoresizingMaskOptions {
    NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable
}

/// Glass showing what is behind the window.
fn behind_window(corner_radius: f64) -> Retained<NSView> {
    if has_liquid_glass() {
        let view = NSGlassEffectView::new(mtm());
        view.setStyle(NSGlassEffectViewStyle::Regular);
        view.setCornerRadius(corner_radius);
        Retained::into_super(view)
    } else {
        let view = NSVisualEffectView::new(mtm());
        // The most see-through of the materials that follow light and dark.
        view.setMaterial(NSVisualEffectMaterial::Popover);
        view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        // Blurred also while another app is active.
        view.setState(NSVisualEffectState::Active);
        Retained::into_super(view)
    }
}

/// A small piece of glass floating over the window's own content, such as a zoom level.
/// Returns the view to place; `content` fills it.
pub fn bubble(content: &NSView) -> Retained<NSView> {
    content.setAutoresizingMask(fills_parent());
    if has_liquid_glass() {
        let view = NSGlassEffectView::new(mtm());
        view.setContentView(Some(content));
        Retained::into_super(view)
    } else {
        let view = NSVisualEffectView::new(mtm());
        view.setMaterial(NSVisualEffectMaterial::Popover);
        view.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        view.setState(NSVisualEffectState::Active);
        view.addSubview(content);
        Retained::into_super(view)
    }
}

/// Rounds a [`bubble`]'s ends.
pub fn round_bubble(view: &NSView, radius: f64) {
    if let Some(glass) = has_liquid_glass().then(|| view.downcast_ref::<NSGlassEffectView>()).flatten() {
        glass.setCornerRadius(radius);
    } else {
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            layer.setCornerRadius(radius);
            layer.setMasksToBounds(true);
        }
    }
}

pub struct Glass {
    window: Retained<NSWindow>,
    root: Retained<Backdrop>,
    /// The black or white laid over the glass; opaque when there is no glass.
    tint: Retained<Backdrop>,
    material: RefCell<Option<Retained<NSView>>>,
    papers: RefCell<Vec<Retained<Backdrop>>>,
    corner_radius: f64,
    transparency: Cell<u8>,
}

impl Glass {
    /// Puts the background behind everything later added to `root`, which fills `window`.
    pub fn new(window: &NSWindow, root: &Backdrop, corner_radius: f64) -> Glass {
        let tint = Backdrop::new(Some(base()), &[]);
        tint.setFrame(root.bounds());
        tint.setAutoresizingMask(fills_parent());
        root.addSubview(&tint);
        let glass = Glass {
            window: window.retain(),
            root: root.retain(),
            tint,
            material: RefCell::new(None),
            papers: RefCell::default(),
            corner_radius,
            transparency: Cell::new(0),
        };
        glass.set(0);
        glass
    }

    /// An area where text is read or written, which keeps a denser tint over the glass.
    /// The caller places it in `root`, below the content.
    pub fn paper(&self) -> Retained<Backdrop> {
        let paper = Backdrop::new(Some(base()), &[]);
        shade(&paper, self.effective());
        self.root.addSubview(&paper);
        self.papers.borrow_mut().push(paper.clone());
        paper
    }

    fn effective(&self) -> u8 {
        if reduce_transparency() { 0 } else { self.transparency.get() }
    }

    /// Applies the chosen transparency, 0 (solid) to 100.
    pub fn set(&self, transparency: u8) {
        self.transparency.set(transparency.min(glass::MAXIMUM));
        let level = self.effective();
        let solid = level == 0;
        if solid {
            if let Some(material) = self.material.take() {
                material.removeFromSuperview();
            }
        } else if self.material.borrow().is_none() {
            let material = behind_window(self.corner_radius);
            material.setFrame(self.root.bounds());
            material.setAutoresizingMask(fills_parent());
            self.root.addSubview_positioned_relativeTo(&material, NSWindowOrderingMode::Below, Some(&self.tint));
            *self.material.borrow_mut() = Some(material);
        }
        self.tint.setAlphaValue(glass::frame_tint(level));
        for paper in self.papers.borrow().iter() {
            shade(paper, level);
        }
        self.window.setOpaque(solid);
        let background = if solid { base() } else { NSColor::clearColor() };
        self.window.setBackgroundColor(Some(&background));
        self.window.invalidateShadow();
    }

    /// Re-applies the setting, after an accessibility setting changed.
    pub fn refresh(&self) {
        self.set(self.transparency.get());
    }
}

fn shade(paper: &Backdrop, transparency: u8) {
    let opacity = glass::content_layer(transparency);
    paper.setHidden(opacity <= 0.0);
    paper.setAlphaValue(opacity);
}
