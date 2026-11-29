//! Line numbers beside the text. Line starts are cached and rebuilt only when the text
//! changes, so scrolling large files stays cheap.

use std::cell::{Cell, RefCell};

use blankr_core::text::{line_of, line_starts_utf16};
use blankr_ui::mac::{mtm, ns};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSFontWeightRegular, NSForegroundColorAttributeName, NSRulerOrientation,
    NSRulerView, NSScrollView, NSStringDrawing, NSTextView, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::platform::{Attributes, attributes};

pub struct Ivars {
    /// UTF-16 offset of each line; empty when the text has changed.
    starts: RefCell<Vec<usize>>,
    zoom: Cell<f64>,
}

define_class!(
    // SAFETY: NSRulerView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSRulerView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrLineRuler"]
    #[ivars = Ivars]
    pub struct Ruler;

    impl Ruler {
        #[unsafe(method(drawHashMarksAndLabelsInRect:))]
        fn draw_labels(&self, _rect: NSRect) {
            self.draw();
        }
    }
);

impl Ruler {
    pub fn new(view: &NSTextView, scroll: &NSScrollView) -> Retained<Ruler> {
        let this = Ruler::alloc(mtm())
            .set_ivars(Ivars { starts: RefCell::new(Vec::new()), zoom: Cell::new(1.0) });
        // SAFETY: NSRulerView's designated initializer.
        let this: Retained<Ruler> = unsafe {
            msg_send![super(this), initWithScrollView: Some(scroll), orientation: NSRulerOrientation::VerticalRuler]
        };
        // SAFETY: the text view outlives its ruler.
        this.setClientView(Some(view));
        this.setRuleThickness(40.0);
        // Views don't clip their drawing by default, and the ruler's divider line would run
        // up through the tab bar.
        this.setClipsToBounds(true);
        this
    }

    /// Rulers sit outside the magnified clip view, so they follow the zoom themselves.
    pub fn set_zoom(&self, zoom: f64) {
        if self.ivars().zoom.replace(zoom) != zoom {
            self.invalidate();
        }
    }

    /// Call when the text changes.
    pub fn invalidate(&self) {
        self.ivars().starts.borrow_mut().clear();
        self.setNeedsDisplay(true);
    }

    fn text_attributes(&self) -> Retained<Attributes> {
        // SAFETY: AppKit's constants.
        let font = unsafe {
            NSFont::monospacedDigitSystemFontOfSize_weight(10.5 * self.ivars().zoom.get(), NSFontWeightRegular)
        };
        let color = NSColor::tertiaryLabelColor();
        // SAFETY: AppKit's attribute name constants.
        let (font_key, color_key) = unsafe { (NSFontAttributeName, NSForegroundColorAttributeName) };
        let (font, color): (&AnyObject, &AnyObject) = (font.as_ref(), color.as_ref());
        attributes(&[(font_key, font), (color_key, color)])
    }

    fn client_text_view(&self) -> Option<Retained<NSTextView>> {
        self.clientView()?.downcast::<NSTextView>().ok()
    }

    fn rebuild(&self, text: &NSString, style: &Attributes) {
        if !self.ivars().starts.borrow().is_empty() {
            return;
        }
        let mut units = vec![0u16; text.length()];
        if let Some(buffer) = std::ptr::NonNull::new(units.as_mut_ptr()) {
            // SAFETY: the buffer holds exactly `length` units.
            unsafe { text.getCharacters_range(buffer, objc2_foundation::NSRange::new(0, units.len())) };
        }
        let starts = line_starts_utf16(&units);
        let digits = starts.len().to_string().len().max(3);
        // SAFETY: measuring with valid attributes.
        let digit = unsafe { ns("8").sizeWithAttributes(Some(style)) }.width;
        *self.ivars().starts.borrow_mut() = starts;
        let width = (digits as f64 * digit + 18.0 * self.ivars().zoom.get()).ceil();
        if (self.ruleThickness() - width).abs() > 0.5 {
            self.setRuleThickness(width);
        }
    }

    fn draw(&self) {
        let Some(view) = self.client_text_view() else { return };
        // SAFETY: the view's own layout objects.
        let (Some(layout), Some(container)) = (unsafe { view.layoutManager() }, unsafe { view.textContainer() })
        else {
            return;
        };
        let style = self.text_attributes();
        let text = view.string();
        self.rebuild(&text, &style);
        let starts = self.ivars().starts.borrow();
        let origin = view.textContainerOrigin();
        let visible = view.visibleRect();
        // SAFETY: querying layout for ranges inside the text.
        let characters = unsafe {
            let glyphs = layout.glyphRangeForBoundingRect_inTextContainer(visible, &container);
            layout.characterRangeForGlyphRange_actualGlyphRange(glyphs, std::ptr::null_mut())
        };
        let length = text.length();
        let own: &NSView = self;
        for line in line_of(&starts, characters.location)..starts.len() {
            let start = starts[line];
            if start > characters.location + characters.length {
                break;
            }
            // SAFETY: `start` is within the text; past the end uses the extra line.
            let fragment = unsafe {
                if start >= length {
                    layout.extraLineFragmentRect()
                } else {
                    let glyph = layout.glyphIndexForCharacterAtIndex(start);
                    layout.lineFragmentRectForGlyphAtIndex_effectiveRange(glyph, std::ptr::null_mut())
                }
            };
            let y = own.convertPoint_fromView(NSPoint::new(0.0, fragment.origin.y + origin.y), Some(&view)).y;
            let label = ns(&(line + 1).to_string());
            // SAFETY: measuring and drawing with valid attributes inside drawRect.
            unsafe {
                let size = label.sizeWithAttributes(Some(&style));
                let height = own.convertSize_fromView(NSSize::new(0.0, fragment.size.height), Some(&view)).height;
                let x = self.ruleThickness() - size.width - 8.0 * self.ivars().zoom.get();
                label.drawAtPoint_withAttributes(NSPoint::new(x, y + (height.abs() - size.height) / 2.0), Some(&style));
            }
        }
    }
}
