//! The editor's text view: wrapping, copy and paste rules, clickable checkboxes and the
//! line-number gutter.

use std::cell::{Cell, OnceCell};
use std::path::Path;

use blankr_core::theme::NOTE_FONT_SIZE;
use blankr_core::{DocumentKind, editing, note_paste, text::flatten_line_breaks};
use blankr_ui::mac::{mtm, ns, rect, toggle_checkbox_at};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAttributedStringAppKitDocumentFormats, NSAttributedStringAttachmentConveniences, NSColor, NSEvent, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSMutableParagraphStyle, NSParagraphStyle,
    NSParagraphStyleAttributeName, NSPasteboard, NSPasteboardTypeRTFD, NSPasteboardTypeString, NSScrollView,
    NSTextAlignment, NSTextAttachment, NSTextContainer, NSTextInputClient, NSTextView, NSView,
    NSViewBoundsDidChangeNotification, NSViewFrameDidChangeNotification, NSWritingDirection,
};
use objc2_foundation::{
    NSAttributedString, NSData, NSFileWrapper, NSMutableAttributedString, NSNotificationCenter, NSPoint, NSRange,
    NSRect, NSSize,
};

use super::platform;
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
            if kind == DocumentKind::Note && self.selection_has_attachments() {
                // Preserve the attachment payload even when checklist conversion or
                // flattened text copying is enabled for ordinary prose.
                let _: () = unsafe { msg_send![super(self), copy: sender] };
                return;
            }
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
            if self.ivars().kind.get() == DocumentKind::Note && self.selection_has_attachments() {
                // A cut must retain the embedded data so pasting can move the object.
                let _: () = unsafe { msg_send![super(self), cut: sender] };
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

        #[unsafe(method(insertNewline:))]
        fn insert_newline(&self, sender: Option<&AnyObject>) {
            let finish_heading = self.at_heading_end();
            // SAFETY: NSTextView inserts the paragraph break with its ordinary undo handling.
            let _: () = unsafe { msg_send![super(self), insertNewline: sender] };
            if finish_heading {
                // The old paragraph keeps its heading attributes; the new paragraph's
                // insertion attributes use normal body text and natural writing direction.
                unsafe { self.setTypingAttributes(&markdown_body_attributes()) };
            }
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
        self.setImportsGraphics(kind == DocumentKind::Note);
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

    fn selection_has_attachments(&self) -> bool {
        let selection = self.selectedRange();
        // SAFETY: NSTextView owns its current storage and validates its selection.
        unsafe { self.textStorage() }
            .is_some_and(|storage| platform::has_attachments(&storage.attributedSubstringFromRange(selection)))
    }

    fn insert_clipboard_text(&self) {
        if !self.isEditable() {
            return;
        }
        if self.ivars().kind.get() == DocumentKind::Note {
            let pasteboard = NSPasteboard::generalPasteboard();
            // Native copy/cut publishes RTFD for selections containing attachments.
            // Restore those objects before the clipboard's image or plain-text fallbacks.
            let rich = unsafe { pasteboard.dataForType(NSPasteboardTypeRTFD) }.and_then(|data| unsafe {
                NSAttributedString::initWithRTFD_documentAttributes(NSAttributedString::alloc(), &data, None)
            });
            if let Some(rich) = rich.filter(|rich| platform::has_attachments(rich)) {
                let rich = platform::normalized_after_rtf_read(&rich);
                unsafe {
                    self.insertText_replacementRange(&rich, self.selectedRange());
                    self.setTypingAttributes(&markdown_body_attributes());
                }
                return;
            }
            // The original clipboard image is copied into the note's attachment.
            if let Some(image) = NSImage::initWithPasteboard(NSImage::alloc(), &pasteboard)
                && let Some(data) = image.TIFFRepresentation()
            {
                let wrapper = NSFileWrapper::initRegularFileWithContents(NSFileWrapper::alloc(), &data);
                wrapper.setPreferredFilename(Some(&ns("Clipboard image.tiff")));
                self.insert_attachment(&wrapper, Some(&image));
                return;
            }
        }
        // SAFETY: AppKit's pasteboard type constant; a string is valid text to insert.
        unsafe {
            if let Some(text) = NSPasteboard::generalPasteboard().stringForType(NSPasteboardTypeString) {
                let text = if self.ivars().kind.get() == DocumentKind::Note {
                    let pasted = note_paste::parse(&text.to_string());
                    if !pasted.headings.is_empty() {
                        let styled = self.attributed_markdown(&pasted);
                        self.insertText_replacementRange(&styled, self.selectedRange());
                        // A trailing blank paragraph starts with body text, even after a heading.
                        if styled.string().hasSuffix(&ns("\n")) {
                            self.setTypingAttributes(&markdown_body_attributes());
                        }
                        return;
                    }
                    ns(&editing::checklist_from_markdown(&text.to_string()))
                } else {
                    text
                };
                self.insertText_replacementRange(&text, self.selectedRange());
            }
        }
    }

    /// Copies a regular file into the note. Images are displayed at a readable size;
    /// other files retain AppKit's native attachment icon and filename.
    pub fn attach_file(&self, path: &Path) -> std::io::Result<()> {
        if !self.isEditable() || self.ivars().kind.get() != DocumentKind::Note {
            return Err(std::io::Error::other("attachments are available in notes"));
        }
        if !path.is_file() {
            return Err(std::io::Error::other("choose a regular file"));
        }
        let data = NSData::with_bytes(&std::fs::read(path)?);
        let wrapper = NSFileWrapper::initRegularFileWithContents(NSFileWrapper::alloc(), &data);
        wrapper.setPreferredFilename(Some(&ns(&path.file_name().unwrap_or_default().to_string_lossy())));
        let image = NSImage::initWithData(NSImage::alloc(), &data);
        self.insert_attachment(&wrapper, image.as_deref());
        Ok(())
    }

    fn insert_attachment(&self, wrapper: &NSFileWrapper, image: Option<&NSImage>) {
        let attachment = NSTextAttachment::initWithFileWrapper(NSTextAttachment::alloc(), Some(wrapper));
        if let Some(image) = image {
            let size = image.size();
            if size.width > 0.0 && size.height > 0.0 {
                let width = (self.frame().size.width - self.textContainerInset().width * 2.0).clamp(120.0, 480.0);
                let scale = (width / size.width).min(420.0 / size.height).min(1.0);
                attachment.setImage(Some(image));
                attachment.setBounds(rect(0.0, 0.0, size.width * scale, size.height * scale));
            }
        }
        let pasted =
            NSMutableAttributedString::from_attributed_nsstring(&platform::attributed("", &markdown_body_attributes()));
        let selection = self.selectedRange();
        if selection.location > 0
            && self.string().substringWithRange(NSRange::new(selection.location - 1, 1)).to_string() != "\n"
        {
            pasted.appendAttributedString(&platform::attributed("\n", &markdown_body_attributes()));
        }
        pasted.appendAttributedString(&NSAttributedString::attributedStringWithAttachment(&attachment));
        pasted.appendAttributedString(&platform::attributed("\n", &markdown_body_attributes()));
        // Standard NSTextView insertion notifies autosave and is a single undo operation.
        unsafe {
            self.insertText_replacementRange(&pasted, selection);
            self.setTypingAttributes(&markdown_body_attributes());
        }
    }

    fn at_heading_end(&self) -> bool {
        let selection = self.selectedRange();
        if self.ivars().kind.get() != DocumentKind::Note || selection.length != 0 {
            return false;
        }
        let text = self.string();
        let paragraph = text.paragraphRangeForRange(selection);
        let contents = text.substringWithRange(paragraph).to_string();
        let contents = contents.trim_end_matches(['\r', '\n', '\u{2028}', '\u{2029}']);
        if selection.location != paragraph.location + blankr_core::text::utf16_len(contents) {
            return false;
        }
        // SAFETY: AppKit's paragraph-style key; a text view stores NSParagraphStyle values.
        unsafe { self.typingAttributes().objectForKey(NSParagraphStyleAttributeName) }
            .and_then(|value| value.downcast::<NSParagraphStyle>().ok())
            .is_some_and(|style| style.headerLevel() > 0)
    }

    fn attributed_markdown(&self, pasted: &note_paste::NotePaste) -> Retained<NSMutableAttributedString> {
        let styled = attributed_markdown(pasted);
        let selection = self.selectedRange();
        let existing = self.string();
        let before =
            selection.location.checked_sub(1).map(|at| existing.substringWithRange(NSRange::new(at, 1)).to_string());
        let end = selection.location + selection.length;
        let after = (end < existing.length()).then(|| existing.substringWithRange(NSRange::new(end, 1)).to_string());
        let is_break = |text: &str| text.starts_with(['\r', '\n', '\u{2028}', '\u{2029}']);
        // A block paste in the middle of a paragraph gives both surrounding pieces
        // their own paragraphs, so their fonts and paragraph styles stay separate.
        if before.as_deref().is_some_and(|text| !is_break(text)) && !pasted.text.starts_with('\n') {
            styled.insertAttributedString_atIndex(&platform::attributed("\n", &self.typingAttributes()), 0);
        }
        if after.as_deref().is_some_and(|text| !is_break(text)) && !pasted.text.ends_with('\n') {
            // The boundary belongs to the pasted final paragraph, including its style.
            let last = styled
                .length()
                .checked_sub(1)
                .map(|at| unsafe { styled.attributesAtIndex_effectiveRange(at, std::ptr::null_mut()) });
            let attributes = last.unwrap_or_else(markdown_body_attributes);
            styled.appendAttributedString(&platform::attributed("\n", &attributes));
        }
        styled
    }
}

/// Natural paragraph direction lets AppKit choose the correct edge for Persian and English.
fn markdown_body_attributes() -> Retained<platform::Attributes> {
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(NSTextAlignment::Natural);
    paragraph.setBaseWritingDirection(NSWritingDirection::Natural);
    // SAFETY: AppKit's keys, with values of their documented types.
    unsafe {
        platform::attributes(&[
            (NSFontAttributeName, platform::note_font().as_ref()),
            (NSForegroundColorAttributeName, NSColor::textColor().as_ref()),
            (NSParagraphStyleAttributeName, paragraph.as_ref()),
        ])
    }
}

/// Build the whole replacement before inserting it, so text and heading styles share one undo.
fn attributed_markdown(pasted: &note_paste::NotePaste) -> Retained<NSMutableAttributedString> {
    let text = ns(&pasted.text);
    let styled = NSMutableAttributedString::from_attributed_nsstring(&platform::attributed(
        &pasted.text,
        &markdown_body_attributes(),
    ));
    for heading in &pasted.headings {
        let range = NSRange::new(heading.start, heading.len);
        let paragraph_range = text.paragraphRangeForRange(range);
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setAlignment(NSTextAlignment::Natural);
        paragraph.setBaseWritingDirection(NSWritingDirection::Natural);
        paragraph.setHeaderLevel(heading.level.into());
        paragraph.setParagraphSpacingBefore(NOTE_FONT_SIZE * heading.space_before());
        paragraph.setParagraphSpacing(NOTE_FONT_SIZE * heading.space_after());
        let font = NSFont::boldSystemFontOfSize(NOTE_FONT_SIZE * heading.font_scale());
        // SAFETY: heading and paragraph offsets are inside the parsed UTF-16 text, and
        // the values match AppKit's font and paragraph attribute keys.
        unsafe {
            styled.addAttribute_value_range(NSFontAttributeName, &font, paragraph_range);
            styled.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, paragraph_range);
        }
    }
    styled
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
