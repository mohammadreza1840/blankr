//! The status bar under Markdown and code, and the badge that shows a new zoom level.

use blankr_ui::mac::{Backdrop, Debounce, Edge, chrome, label, mtm, ns, place_text, rect, text_width};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSColor, NSFont, NSFontDescriptorSystemDesignRounded,
    NSFontWeightRegular, NSFontWeightSemibold, NSTextAlignment, NSTextField, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
};

pub struct StatusBar {
    pub view: Retained<Backdrop>,
    left: Retained<NSTextField>,
    right: Retained<NSTextField>,
    scale: std::cell::Cell<f64>,
}

impl StatusBar {
    pub fn new() -> StatusBar {
        let view = Backdrop::new(Some(chrome()), &[Edge::Top]);
        // SAFETY: AppKit's weight constant.
        let font = NSFont::systemFontOfSize_weight(10.5, unsafe { NSFontWeightRegular });
        let color = NSColor::secondaryLabelColor();
        let left = label("", &font, &color);
        let right = label("", &font, &color);
        right.setAlignment(NSTextAlignment::Right);
        view.addSubview(&left);
        view.addSubview(&right);
        StatusBar { view, left, right, scale: std::cell::Cell::new(1.0) }
    }

    pub fn height(scale: f64) -> f64 {
        22.0 * scale
    }

    pub fn show(&self, left: &str, right: &str, tooltip: Option<&str>, scale: f64) {
        self.scale.set(scale);
        // SAFETY: AppKit's weight constant.
        let font = NSFont::systemFontOfSize_weight(10.5 * scale, unsafe { NSFontWeightRegular });
        for (field, text) in [(&self.left, left), (&self.right, right)] {
            field.setFont(Some(&font));
            field.setStringValue(&ns(text));
        }
        self.view.setToolTip(tooltip.map(ns).as_deref());
        self.layout();
    }

    pub fn layout(&self) {
        let scale = self.scale.get();
        let size = self.view.bounds().size;
        let padding = 12.0 * scale;
        let height = self.left.fittingSize().height;
        let y = ((size.height - height) / 2.0).round();
        let right = text_width(&self.right);
        place_text(&self.right, rect(size.width - padding - right, y, right, height));
        let left = (size.width - 2.0 * padding - right - 6.0 * scale).max(0.0);
        place_text(&self.left, rect(padding, y, left, height));
    }
}

pub struct ZoomBadge {
    pub view: Retained<NSVisualEffectView>,
    text: Retained<NSTextField>,
    hide: Debounce,
}

impl ZoomBadge {
    pub fn new() -> ZoomBadge {
        let view = NSVisualEffectView::new(mtm());
        view.setMaterial(NSVisualEffectMaterial::Popover);
        view.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        view.setState(NSVisualEffectState::Active);
        view.setWantsLayer(true);
        view.setAlphaValue(0.0);
        view.setHidden(true);
        let font = NSFont::systemFontOfSize(12.0);
        let text = label("", &font, &NSColor::labelColor());
        text.setAlignment(NSTextAlignment::Center);
        view.addSubview(&text);
        ZoomBadge { view, text, hide: Debounce::default() }
    }

    /// Shows `percent`, centered `top` points below the top of a `width`-wide parent.
    pub fn flash(&self, percent: i32, scale: f64, width: f64, top: f64) {
        // SAFETY: AppKit's weight and design constants.
        let font = unsafe {
            let base = NSFont::systemFontOfSize_weight(12.0 * scale, NSFontWeightSemibold);
            base.fontDescriptor()
                .fontDescriptorWithDesign(NSFontDescriptorSystemDesignRounded)
                .and_then(|d| NSFont::fontWithDescriptor_size(&d, 12.0 * scale))
                .unwrap_or(base)
        };
        self.text.setFont(Some(&font));
        self.text.setStringValue(&ns(&format!("{percent}%")));
        let fit = self.text.fittingSize();
        let (w, h) = ((fit.width + 24.0 * scale).ceil(), (fit.height + 12.0 * scale).ceil());
        self.view.setFrame(rect(((width - w) / 2.0).round(), top, w, h));
        self.text.setFrame(rect(0.0, ((h - fit.height) / 2.0).round(), w, fit.height));
        if let Some(layer) = self.view.layer() {
            layer.setCornerRadius(h / 2.0);
            layer.setMasksToBounds(true);
        }
        self.view.setHidden(false);
        fade(&self.view, 1.0);
        let view = self.view.clone();
        self.hide.schedule(1.1, move || fade(&view, 0.0));
    }
}

fn fade(view: &NSVisualEffectView, alpha: f64) {
    NSAnimationContext::beginGrouping();
    NSAnimationContext::currentContext().setDuration(0.2);
    view.animator().setAlphaValue(alpha);
    NSAnimationContext::endGrouping();
}
