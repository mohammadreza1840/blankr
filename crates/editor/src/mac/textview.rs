//! The editor's text view: wrapping, copy and paste rules, clickable checkboxes and the
//! line-number gutter.

use std::cell::{Cell, OnceCell};

use blankr_core::{DocumentKind, editing, text::flatten_line_breaks};
use blankr_ui::mac::{mtm, ns, rect, toggle_checkbox_at};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSEvent, NSPasteboard, NSPasteboardTypeString, NSScrollView, NSTextContainer, NSTextInputClient, NSTextView,
    NSView, NSViewBoundsDidChangeNotification, NSViewFrameDidChangeNotification,
};
use objc2_foundation::{NSNotificationCenter, NSPoint, NSRect, NSSize};

use super::ruler::Ruler;

pub struct Ivars {
    kind: Cell<DocumentKind>,
    wraps: Cell<bool>,
    observing: Cell<bool>,
    /// Whether notes check spelling, remembered while code (which never does) is shown.
    note_spelling: OnceCell<bool>,
    ruler: OnceCell<Retained<Ruler>>,
}

impl Default for Ivars {
    fn default() -> Self {
        Ivars {
            kind: Cell::new(DocumentKind::Note),
            wraps: Cell::new(true),
            observing: Cell::new(false),
            note_spelling: OnceCell::new(),
            ruler: OnceCell::new(),
        }
    }
}

define_class!(
    // SAFETY: NSTextView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrTextView"]
    #[ivars = Ivars]
    pub struct TextView;

    impl TextView {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.clickCount() == 1 && self.ivars().kind.get() == DocumentKind::Note {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
                if toggle_checkbox_at(self, point) {
                    return;
                }
            }
            // SAFETY: forwarding to NSTextView.
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
        }

        #[unsafe(method(copy:))]
        fn copy_selection(&self, sender: Option<&AnyObject>) {
            let selection = self.selectedRange();
            if selection.length == 0 {
                return;
            }
            let kind = self.ivars().kind.get();
            let viewer = kind.is_viewer();
            let text = self.string().substringWithRange(selection).to_string();
            let copied = if kind == DocumentKind::Note { editing::checklist_to_markdown(&text) } else { text.clone() };
            if !viewer && copied == text && super::with(|app| app.copy_preserves_line_breaks()).unwrap_or(true) {
                // SAFETY: forwarding to NSTextView preserves ordinary rich text.
                let _: () = unsafe { msg_send![super(self), copy: sender] };
                return;
            }
            self.copy_plain_text(copied);
        }

        #[unsafe(method(cut:))]
        fn cut_selection(&self, sender: Option<&AnyObject>) {
            let selection = self.selectedRange();
            if !self.isEditable() || selection.length == 0 {
                return;
            }
            if self.ivars().kind.get() == DocumentKind::Note {
                let text = self.string().substringWithRange(selection).to_string();
                let copied = editing::checklist_to_markdown(&text);
                if copied != text {
                    if self.copy_plain_text(copied) {
                        // SAFETY: standard deletion records undo and notifies the text view's delegate.
                        let _: () = unsafe { msg_send![super(self), delete: sender] };
                    }
                    return;
                }
            }
            // SAFETY: forwarding ordinary rich text and source cuts to NSTextView.
            let _: () = unsafe { msg_send![super(self), cut: sender] };
        }

        #[unsafe(method(paste:))]
        fn paste_plain(&self, _sender: Option<&AnyObject>) {
            self.insert_clipboard_text();
        }

        #[unsafe(method(pasteAsPlainText:))]
        fn paste_as_plain_text(&self, _sender: Option<&AnyObject>) {
            self.insert_clipboard_text();
        }

        #[unsafe(method(clipViewChanged:))]
        fn clip_view_changed(&self, _notification: Option<&AnyObject>) {
            if self.ivars().wraps.get() {
                self.keep_wrapped_width_in_sync();
            }
        }
    }
);

impl TextView {
    pub fn new(frame: NSRect, container: &NSTextContainer) -> Retained<TextView> {
        let this = TextView::alloc(mtm()).set_ivars(Ivars::default());
        // SAFETY: NSTextView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame, textContainer: container] }
    }

    fn scroll_view(&self) -> Option<Retained<NSScrollView>> {
        self.enclosingScrollView()
    }

    pub fn ruler(&self) -> Option<&Ruler> {
        self.ivars().ruler.get().map(|r| &**r)
    }

    /// Notes: proportional rich text, wrapped, roomy margins.
    /// Markdown and code: monospaced source, read-only unless editing.
    pub fn configure(&self, kind: DocumentKind, editable: bool, wraps: bool, line_numbers: bool) {
        let note_spelling = *self.ivars().note_spelling.get_or_init(|| self.isContinuousSpellCheckingEnabled());
        self.ivars().kind.set(kind);
        self.setEditable(editable);
        self.setSelectable(true);
        self.setUsesFindBar(true);
        self.setIncrementalSearchingEnabled(true);

        let code = kind.is_viewer();
        // With the gutter showing, notes don't need their wide left margin as well.
        self.setTextContainerInset(if code {
            NSSize::new(12.0, 14.0)
        } else {
            NSSize::new(if line_numbers { 20.0 } else { 48.0 }, 40.0)
        });
        self.setContinuousSpellCheckingEnabled(!code && note_spelling);
        self.setAutomaticLinkDetectionEnabled(false);
        self.setSmartInsertDeleteEnabled(!code);

        // Gutter first: it takes width from the visible area that wrapping sizes against.
        if let Some(scroll) = self.scroll_view() {
            if line_numbers && self.ivars().ruler.get().is_none() {
                let ruler = Ruler::new(self, &scroll);
                ruler.set_zoom(scroll.magnification());
                let _ = self.ivars().ruler.set(ruler);
            }
            if let Some(ruler) = self.ruler() {
                scroll.setVerticalRulerView(Some(ruler));
            }
            scroll.setHasVerticalRuler(line_numbers);
            scroll.setRulersVisible(line_numbers);
            if let Some(ruler) = self.ruler() {
                ruler.invalidate();
            }
            scroll.tile();
        }
        self.set_wrapping(!code || wraps);
    }

    fn set_wrapping(&self, wraps: bool) {
        let (Some(container), Some(scroll)) = (unsafe { self.textContainer() }, self.scroll_view()) else { return };
        self.ivars().wraps.set(wraps);
        let clip = scroll.contentView();
        self.observe(&clip);
        let width = usable_width(&clip);
        if wraps {
            self.setHorizontallyResizable(false);
            container.setWidthTracksTextView(true);
            container.setContainerSize(NSSize::new(width, f64::MAX));
            self.setFrameSize(NSSize::new(width, self.frame().size.height));
            scroll.setHasHorizontalScroller(false);
            self.keep_wrapped_width_in_sync();
        } else {
            container.setWidthTracksTextView(false);
            container.setContainerSize(NSSize::new(f64::MAX, f64::MAX));
            self.setHorizontallyResizable(true);
            self.setMinSize(NSSize::new(width, 0.0));
            self.setFrameSize(NSSize::new(width, self.frame().size.height));
            self.sizeToFit();
            scroll.setHasHorizontalScroller(true);
            // Only show the bar when a line is actually wider than the view.
            scroll.setAutohidesScrollers(true);
        }
        self.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable);
    }

    /// When lines wrap, the text must be exactly as wide as what's visible. Zooming and
    /// resizing can leave it a little wider, which allows a stray sideways scroll that hides
    /// the start of every line, so re-pin the width (and the left edge) when the view changes.
    fn observe(&self, clip: &NSView) {
        if self.ivars().observing.replace(true) {
            return;
        }
        clip.setPostsFrameChangedNotifications(true);
        clip.setPostsBoundsChangedNotifications(true);
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: AppKit's notification names; the view lives as long as the program.
        unsafe {
            for name in [NSViewFrameDidChangeNotification, NSViewBoundsDidChangeNotification] {
                center.addObserver_selector_name_object(self, sel!(clipViewChanged:), Some(name), Some(clip));
            }
        }
    }

    fn keep_wrapped_width_in_sync(&self) {
        let Some(scroll) = self.scroll_view() else { return };
        let clip = scroll.contentView();
        let width = usable_width(&clip);
        if (self.frame().size.width - width).abs() > 0.5 {
            self.setFrameSize(NSSize::new(width, self.frame().size.height));
        }
        let left = start_origin(&clip).x;
        let bounds = clip.bounds();
        if (bounds.origin.x - left).abs() > 0.5 {
            clip.scrollToPoint(NSPoint::new(left, bounds.origin.y));
            scroll.reflectScrolledClipView(&clip);
        }
    }

    /// Scrolls to the top-left of the text (used when a tab is shown).
    pub fn scroll_to_start(&self) {
        let Some(scroll) = self.scroll_view() else { return };
        let clip = scroll.contentView();
        clip.scrollToPoint(start_origin(&clip));
        scroll.reflectScrolledClipView(&clip);
    }

    fn copy_plain_text(&self, mut text: String) -> bool {
        // Convert checklists before flattening; source always keeps its exact line breaks.
        if !self.ivars().kind.get().is_viewer() && !super::with(|app| app.copy_preserves_line_breaks()).unwrap_or(true)
        {
            text = flatten_line_breaks(&text);
        }
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        // SAFETY: AppKit's pasteboard type constant.
        pasteboard.setString_forType(&ns(&text), unsafe { NSPasteboardTypeString })
    }

    fn insert_clipboard_text(&self) {
        if !self.isEditable() {
            return;
        }
        // SAFETY: AppKit's pasteboard type constant; a string is valid text to insert.
        unsafe {
            if let Some(text) = NSPasteboard::generalPasteboard().stringForType(NSPasteboardTypeString) {
                let text = if self.ivars().kind.get() == DocumentKind::Note {
                    ns(&editing::checklist_from_markdown(&text.to_string()))
                } else {
                    text
                };
                self.insertText_replacementRange(&text, self.selectedRange());
            }
        }
    }
}

/// Visible width for text. The line-number gutter floats over the clip view and is
/// reported as a content inset, so it has to be subtracted (insets are in document units).
fn usable_width(clip: &objc2_app_kit::NSClipView) -> f64 {
    let insets = clip.contentInsets();
    clip.bounds().size.width - insets.left - insets.right
}

/// The scroll position that shows the very start of the text. With the gutter visible this
/// is not (0, 0) but (-gutter, 0); AppKit's constraint logic knows the insets.
fn start_origin(clip: &objc2_app_kit::NSClipView) -> NSPoint {
    let size = clip.bounds().size;
    clip.constrainBoundsRect(rect(-1e7, -1e7, size.width, size.height)).origin
}
