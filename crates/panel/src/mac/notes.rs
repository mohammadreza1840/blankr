//! Quick Notes: a row of notes and one plain text area. Everything is saved as you type.

use std::cell::{Cell, RefCell};

use blankr_core::editing;
use blankr_store::Notes;
use blankr_ui::mac::{
    Backdrop, Debounce, Edge, IconButton, Style, apply_edit, font, idle_tab, label, mtm, ns, rect, selected_tab,
    separator, text_width, toggle_checkbox_at,
};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityRadioButtonRole, NSAutoresizingMaskOptions, NSBezierPath, NSColor, NSControl,
    NSControlTextEditingDelegate, NSEvent, NSFocusRingType, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSMenu, NSMenuItem, NSPasteboard, NSPasteboardTypeString, NSScrollView, NSTextField,
    NSTextFieldDelegate, NSTextInputClient, NSTextView, NSView,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSRange, NSRect, NSSize, NSString};

use super::window::WIDTH;

const CHIPS: f64 = 40.0;
const FOOTER: f64 = 32.0;
/// Typing pauses this long before a note is written to disk.
const SAVE_AFTER: f64 = 0.25;
const UNDO_FOR: f64 = 8.0;

define_class!(
    // SAFETY: NSTextView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrNoteText"]
    struct NoteText;

    impl NoteText {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.clickCount() == 1 {
                let point = self.convertPoint_fromView(event.locationInWindow(), None);
                if toggle_checkbox_at(self, point) {
                    return;
                }
            }
            // SAFETY: forwarding to NSTextView.
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
        }

        #[unsafe(method(copy:))]
        fn copy_selection(&self, _sender: Option<&AnyObject>) {
            self.copy_to_clipboard();
        }

        #[unsafe(method(cut:))]
        fn cut_selection(&self, sender: Option<&AnyObject>) {
            if !self.isEditable() || !self.copy_to_clipboard() {
                return;
            }
            // SAFETY: standard deletion records undo and calls didChangeText to save the note.
            let _: () = unsafe { msg_send![super(self), delete: sender] };
        }

        #[unsafe(method(paste:))]
        fn paste_plain(&self, _sender: Option<&AnyObject>) {
            self.insert_clipboard_text();
        }

        #[unsafe(method(pasteAsPlainText:))]
        fn paste_as_plain_text(&self, _sender: Option<&AnyObject>) {
            self.insert_clipboard_text();
        }

        #[unsafe(method(didChangeText))]
        fn changed(&self) {
            // SAFETY: forwarding to NSTextView.
            let _: () = unsafe { msg_send![super(self), didChangeText] };
            super::with(|app| app.with_notes_view(|view, _| view.text_changed()));
        }

        // Return continues a checklist or numbered list.
        #[unsafe(method(insertNewline:))]
        fn insert_newline(&self, sender: Option<&AnyObject>) {
            let selection = self.selectedRange();
            let text = self.string();
            let range = text.lineRangeForRange(NSRange::new(selection.location, 0));
            let line = text.substringWithRange(range).to_string();
            let edit = (text.length() > 0)
                .then(|| editing::note_newline(&line, range.location, selection.location, selection.length))
                .flatten();
            match edit {
                Some(edit) => {
                    apply_edit(self, &edit);
                    self.scrollRangeToVisible(NSRange::new(edit.caret, 0));
                }
                // SAFETY: forwarding to NSTextView.
                None => unsafe { msg_send![super(self), insertNewline: sender] },
            }
        }
    }
);

impl NoteText {
    fn copy_to_clipboard(&self) -> bool {
        let selection = self.selectedRange();
        if selection.length == 0 {
            return false;
        }
        let text = self.string().substringWithRange(selection).to_string();
        let text = editing::checklist_to_markdown(&text);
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
                let text = ns(&editing::checklist_from_markdown(&text.to_string()));
                self.insertText_replacementRange(&text, self.selectedRange());
            }
        }
    }
}

struct ChipIvars {
    id: i64,
    selected: bool,
}

define_class!(
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrNoteChip"]
    #[ivars = ChipIvars]
    struct Chip;

    impl Chip {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let shape = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.bounds(), 5.0, 5.0);
            if self.ivars().selected { selected_tab() } else { idle_tab() }.setFill();
            shape.fill();
            if self.ivars().selected {
                NSColor::controlAccentColor().colorWithAlphaComponent(0.12).setFill();
                shape.fill();
                separator().setStroke();
                shape.stroke();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let id = self.ivars().id;
            let rename = event.clickCount() >= 2;
            // Rebuilding the row removes this view, so act after the click is over.
            blankr_ui::mac::after(0.0, move || {
                super::with(|app| {
                    app.with_notes_view(|view, notes| {
                        if rename { view.start_rename(notes, id) } else { view.select(notes, id) }
                    })
                });
            });
        }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> Option<Retained<NSMenu>> {
            let menu = NSMenu::new(mtm());
            let item = |title: &str, action: Sel| {
                // SAFETY: this view implements both actions.
                let item: Retained<NSMenuItem> =
                    unsafe { menu.addItemWithTitle_action_keyEquivalent(&ns(title), Some(action), &ns("")) };
                // SAFETY: the menu is gone before the view is.
                unsafe { item.setTarget(Some(self)) };
            };
            item("Rename", sel!(blankrRenameNote:));
            item("Delete", sel!(blankrDeleteNote:));
            Some(menu)
        }

        #[unsafe(method(blankrRenameNote:))]
        fn rename_note(&self, _sender: Option<&AnyObject>) {
            let id = self.ivars().id;
            blankr_ui::mac::after(0.0, move || {
                super::with(|app| app.with_notes_view(|view, notes| view.start_rename(notes, id)));
            });
        }

        #[unsafe(method(blankrDeleteNote:))]
        fn delete_note(&self, _sender: Option<&AnyObject>) {
            let id = self.ivars().id;
            blankr_ui::mac::after(0.0, move || {
                super::with(|app| app.with_notes_view(|view, notes| view.delete(notes, id)));
            });
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            let id = self.ivars().id;
            blankr_ui::mac::after(0.0, move || {
                super::with(|app| app.with_notes_view(|view, notes| view.select(notes, id)));
            });
            true
        }
    }
);

define_class!(
    // SAFETY: NSObject allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrNoteRename"]
    struct Rename;

    unsafe impl NSObjectProtocol for Rename {}

    unsafe impl NSControlTextEditingDelegate for Rename {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn command(&self, _control: &NSControl, _editor: &NSTextView, command: Sel) -> bool {
            let cancel = command == sel!(cancelOperation:);
            let done = cancel || command == sel!(insertNewline:);
            if done {
                blankr_ui::mac::after(0.0, move || {
                    super::with(|app| app.with_notes_view(|view, notes| view.finish_rename(notes, !cancel)));
                });
            }
            done
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn ended(&self, _notification: &NSNotification) {
            blankr_ui::mac::after(0.0, || {
                super::with(|app| app.with_notes_view(|view, notes| view.finish_rename(notes, true)));
            });
        }
    }

    unsafe impl NSTextFieldDelegate for Rename {}
);

fn button(help: &str, symbol: &str, action: impl Fn() + 'static) -> Retained<IconButton> {
    let button = IconButton::new(Style::tool(1.0), help, action);
    // SAFETY: AppKit's weight constant.
    button.set_symbol(symbol, 13.0, unsafe { NSFontWeightRegular });
    button
}

pub struct NotesView {
    pub view: Retained<Backdrop>,
    strip_scroll: Retained<NSScrollView>,
    strip: Retained<Backdrop>,
    scroll: Retained<NSScrollView>,
    text: Retained<NoteText>,
    placeholder: Retained<NSTextField>,
    status: Retained<NSTextField>,
    undo: Retained<IconButton>,
    checklist: Retained<IconButton>,
    delete: Retained<IconButton>,
    rename_delegate: Retained<Rename>,
    field: RefCell<Option<(i64, Retained<NSTextField>)>>,
    current: Cell<Option<i64>>,
    deleted: Cell<Option<i64>>,
    dirty: Cell<bool>,
    loading: Cell<bool>,
    save: Debounce,
    expiry: Debounce,
}

/// A scrolling plain-text area that wraps to its width.
fn text_area(frame: NSRect) -> (Retained<NSScrollView>, Retained<NoteText>) {
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), frame);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    let inner = rect(0.0, 0.0, frame.size.width, frame.size.height);
    // SAFETY: NSTextView's designated initializer.
    let text: Retained<NoteText> = unsafe { msg_send![NoteText::alloc(mtm()), initWithFrame: inner] };
    text.setRichText(false);
    text.setAllowsUndo(true);
    text.setUsesFontPanel(false);
    text.setVerticallyResizable(true);
    text.setHorizontallyResizable(false);
    text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
    text.setMinSize(NSSize::new(0.0, frame.size.height));
    // SAFETY: the container belongs to this text view.
    if let Some(container) = unsafe { text.textContainer() } {
        container.setWidthTracksTextView(true);
    }
    text.setTextContainerInset(NSSize::new(10.0, 12.0));
    text.setFont(Some(&font(13.0, unsafe { NSFontWeightRegular })));
    text.setTextColor(Some(&NSColor::labelColor()));
    text.setInsertionPointColor(Some(&NSColor::labelColor()));
    // The panel's own background shows through.
    text.setDrawsBackground(false);
    scroll.setDrawsBackground(false);
    // What you type is what is kept.
    text.setAutomaticQuoteSubstitutionEnabled(false);
    text.setAutomaticDashSubstitutionEnabled(false);
    scroll.setDocumentView(Some(&text));
    (scroll, text)
}

impl NotesView {
    pub fn new() -> NotesView {
        let height = super::window::HEIGHT - 44.0;
        let view = Backdrop::new(None, &[]);
        view.setFrame(rect(0.0, 0.0, WIDTH, height));

        let strip_scroll =
            NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), rect(8.0, 5.0, WIDTH - 48.0, CHIPS - 10.0));
        strip_scroll.setDrawsBackground(false);
        let strip = Backdrop::new(None, &[]);
        strip_scroll.setDocumentView(Some(&strip));
        view.addSubview(&strip_scroll);
        let add = button("New note (\u{2318}N)", "plus", || {
            super::with(|app| app.new_note());
        });
        add.setFrame(rect(WIDTH - 36.0, 7.0, 26.0, 26.0));
        view.addSubview(&add);

        let area = rect(0.0, CHIPS, WIDTH, height - CHIPS - FOOTER);
        let (scroll, text) = text_area(area);
        view.addSubview(&scroll);

        let secondary = NSColor::secondaryLabelColor();
        // SAFETY: AppKit's weight constants.
        let small = font(11.0, unsafe { NSFontWeightRegular });
        let placeholder =
            label("No notes yet. Press + to start one.", &font(13.0, unsafe { NSFontWeightRegular }), &secondary);
        placeholder.setAlignment(objc2_app_kit::NSTextAlignment::Center);
        placeholder.setFrame(rect(20.0, height / 2.0 - 20.0, WIDTH - 40.0, 20.0));
        view.addSubview(&placeholder);

        let footer = Backdrop::new(None, &[Edge::Top]);
        footer.setFrame(rect(0.0, height - FOOTER, WIDTH, FOOTER));
        let status = label("", &small, &NSColor::tertiaryLabelColor());
        status.setFrame(rect(10.0, 9.0, 220.0, 15.0));
        footer.addSubview(&status);
        let undo = IconButton::new(Style::tool(1.0), "Bring the deleted note back", || {
            super::with(|app| app.with_notes_view(|view, notes| view.undo_delete(notes)));
        });
        undo.set_text("Undo delete", &font(11.0, unsafe { NSFontWeightSemibold }), &NSColor::controlAccentColor());
        undo.setFrame(rect(WIDTH - 164.0, 4.0, 90.0, 24.0));
        undo.setHidden(true);
        footer.addSubview(&undo);
        let checklist = button("Checklist", "checklist", || {
            super::with(|app| app.with_notes_view(|view, _| view.insert_checklist()));
        });
        checklist.setFrame(rect(WIDTH - 66.0, 4.0, 26.0, 24.0));
        footer.addSubview(&checklist);
        let delete = button("Delete note", "trash", || {
            super::with(|app| {
                app.with_notes_view(|view, notes| {
                    if let Some(id) = view.current.get() {
                        view.delete(notes, id);
                    }
                })
            });
        });
        delete.setFrame(rect(WIDTH - 36.0, 4.0, 26.0, 24.0));
        footer.addSubview(&delete);
        view.addSubview(&footer);

        // SAFETY: plain NSObject initialization.
        let rename_delegate: Retained<Rename> = unsafe { msg_send![Rename::alloc(mtm()), init] };
        NotesView {
            view,
            strip_scroll,
            strip,
            scroll,
            text,
            placeholder,
            status,
            undo,
            checklist,
            delete,
            rename_delegate,
            field: RefCell::new(None),
            current: Cell::new(None),
            deleted: Cell::new(None),
            dirty: Cell::new(false),
            loading: Cell::new(false),
            save: Debounce::default(),
            expiry: Debounce::default(),
        }
    }

    fn say(&self, message: &str) {
        self.status.setStringValue(&ns(message));
    }

    fn failed(&self, what: &str, error: &blankr_store::Error) {
        self.say(&format!("{what}: {error}"));
        eprintln!("{what}: {error}");
    }

    /// Shows the selected note and the row of notes.
    pub fn reload(&self, notes: &Notes) {
        let list = match notes.list() {
            Ok(list) => list,
            Err(e) => return self.failed("Couldn't read notes", &e),
        };
        let selected = notes.selected().ok().flatten();
        let note = list.iter().find(|n| Some(n.id) == selected).or_else(|| list.last());
        let changed = note.map(|n| n.id) != self.current.get();
        self.current.set(note.map(|n| n.id));
        if let Some(note) = note {
            let body = NSString::from_str(&note.body);
            if changed || self.text.string().to_string() != note.body {
                self.loading.set(true);
                self.text.setString(&body);
                self.loading.set(false);
                // Undo must not reach back into another note.
                if let Some(undo) = self.text.undoManager() {
                    undo.removeAllActions();
                }
                let caret = usize::try_from(note.caret).unwrap_or(0).min(body.length());
                self.text.setSelectedRange(NSRange::new(caret, 0));
                self.text.scrollRangeToVisible(NSRange::new(caret, 0));
                self.say("Saved");
            }
        } else {
            self.say("");
        }
        let empty = note.is_none();
        self.scroll.setHidden(empty);
        self.placeholder.setHidden(!empty);
        self.checklist.set_disabled(empty);
        self.delete.set_disabled(empty);
        self.show_chips(&list);
        if !empty && let Some(window) = self.view.window() {
            window.makeFirstResponder(Some(&self.text));
        }
    }

    fn show_chips(&self, list: &[blankr_store::Note]) {
        self.field.take();
        for old in self.strip.subviews().iter() {
            old.removeFromSuperview();
        }
        let mut x = 0.0;
        let mut selected = None;
        for note in list {
            let chosen = Some(note.id) == self.current.get();
            let chip = Chip::alloc(mtm()).set_ivars(ChipIvars { id: note.id, selected: chosen });
            // SAFETY: NSView's designated initializer.
            let chip: Retained<Chip> = unsafe { msg_send![super(chip), initWithFrame: NSRect::ZERO] };
            // SAFETY: AppKit's weight constants.
            let weight = unsafe { if chosen { NSFontWeightSemibold } else { NSFontWeightRegular } };
            let tint = if chosen { NSColor::labelColor() } else { NSColor::secondaryLabelColor() };
            let title = label(&note.label(), &font(12.0, weight), &tint);
            let width = text_width(&title).clamp(36.0, 140.0);
            title.setFrame(rect(8.0, 6.0, width + 4.0, 16.0));
            chip.addSubview(&title);
            chip.setFrame(rect(x, 0.0, width + 20.0, 28.0));
            let element: &NSView = &chip;
            element.setAccessibilityElement(true);
            // SAFETY: AppKit's role constant.
            element.setAccessibilityRole(Some(unsafe { NSAccessibilityRadioButtonRole }));
            element.setAccessibilityLabel(Some(&ns(&format!("Note {}", note.label()))));
            self.strip.addSubview(&chip);
            if chosen {
                selected = Some(chip.frame());
            }
            x += width + 24.0;
        }
        let visible = self.strip_scroll.contentSize();
        self.strip.setFrame(rect(0.0, 0.0, f64::max(x, visible.width), 28.0));
        if let Some(frame) = selected {
            self.strip.scrollRectToVisible(frame);
        }
    }

    pub fn text_changed(&self) {
        if self.loading.get() {
            return;
        }
        self.dirty.set(true);
        self.say("Saving\u{2026}");
        self.save.schedule(SAVE_AFTER, || {
            super::with(|app| {
                app.with_notes_view(|view, notes| {
                    view.flush(notes);
                    // The note's label may follow its first line.
                    view.refresh_chips(notes);
                })
            });
        });
    }

    fn refresh_chips(&self, notes: &Notes) {
        if self.field.borrow().is_none()
            && let Ok(list) = notes.list()
        {
            self.show_chips(&list);
        }
    }

    /// Writes the current note and cursor position now.
    pub fn flush(&self, notes: &Notes) {
        self.save.cancel();
        let Some(id) = self.current.get() else { return };
        let body = self.text.string().to_string();
        let caret = self.text.selectedRange().location;
        match notes.save(id, &body, i64::try_from(caret).unwrap_or(0)) {
            Ok(()) => {
                if self.dirty.replace(false) {
                    self.say("Saved");
                }
            }
            // The text stays on screen and is tried again on the next change.
            Err(e) => self.failed("Not saved yet", &e),
        }
    }

    pub fn create(&self, notes: &Notes) {
        self.flush(notes);
        if let Err(e) = notes.create() {
            return self.failed("Couldn't add a note", &e);
        }
        self.reload(notes);
    }

    pub fn select(&self, notes: &Notes, id: i64) {
        if self.current.get() == Some(id) {
            return;
        }
        self.flush(notes);
        let _ = notes.select(id);
        self.reload(notes);
    }

    pub fn select_nth(&self, notes: &Notes, n: usize) {
        if let Some(note) = notes.list().ok().and_then(|list| list.into_iter().nth(n)) {
            self.select(notes, note.id);
        }
    }

    pub fn delete(&self, notes: &Notes, id: i64) {
        self.flush(notes);
        let list = notes.list().unwrap_or_default();
        let at = list.iter().position(|n| n.id == id);
        if let Err(e) = notes.delete(id) {
            return self.failed("Couldn't delete", &e);
        }
        if self.current.get() == Some(id) {
            // Move to the neighbour that takes its place.
            let neighbour = at.and_then(|i| list.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| list.get(j))));
            if let Some(neighbour) = neighbour {
                let _ = notes.select(neighbour.id);
            }
            self.current.set(None);
        }
        self.reload(notes);
        self.deleted.set(Some(id));
        self.say("Note deleted");
        self.undo.setHidden(false);
        self.expiry.schedule(UNDO_FOR, || {
            super::with(|app| app.with_notes_view(|view, _| view.forget_deleted()));
        });
    }

    fn forget_deleted(&self) {
        self.deleted.set(None);
        self.undo.setHidden(true);
        self.say("");
    }

    pub fn undo_delete(&self, notes: &Notes) {
        let Some(id) = self.deleted.take() else { return };
        self.flush(notes);
        if let Err(e) = notes.restore(id) {
            return self.failed("Couldn't restore", &e);
        }
        self.expiry.cancel();
        self.undo.setHidden(true);
        self.reload(notes);
    }

    pub fn insert_checklist(&self) {
        let selection = self.text.selectedRange();
        let previous = selection
            .location
            .checked_sub(1)
            .map(|i| self.text.string().substringWithRange(NSRange::new(i, 1)).to_string())
            .and_then(|s| s.chars().next());
        apply_edit(&self.text, &editing::insert_checklist(previous, selection.location, selection.length));
        if let Some(window) = self.view.window() {
            window.makeFirstResponder(Some(&self.text));
        }
    }

    pub fn renaming(&self) -> bool {
        self.field.borrow().is_some()
    }

    pub fn start_rename(&self, notes: &Notes, id: i64) {
        self.select(notes, id);
        let Ok(list) = notes.list() else { return };
        let Some(note) = list.iter().find(|n| n.id == id) else { return };
        let chip = self.strip.subviews().iter().find(|v| v.downcast_ref::<Chip>().is_some_and(|c| c.ivars().id == id));
        let Some(chip) = chip else { return };
        for child in chip.subviews().iter() {
            child.setHidden(true);
        }
        let field = NSTextField::textFieldWithString(&ns(note.title.as_deref().unwrap_or("")), mtm());
        field.setPlaceholderString(Some(&ns(&note.label())));
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        // SAFETY: AppKit's weight constant.
        field.setFont(Some(&font(12.0, unsafe { NSFontWeightMedium })));
        // SAFETY: the delegate lives as long as this view.
        unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*self.rename_delegate))) };
        let width = chip.frame().size.width.max(110.0);
        chip.setFrameSize(NSSize::new(width, 28.0));
        field.setFrame(rect(6.0, 6.0, width - 12.0, 16.0));
        chip.addSubview(&field);
        *self.field.borrow_mut() = Some((id, field.clone()));
        if let Some(window) = self.view.window() {
            window.makeFirstResponder(Some(&field as &NSControl));
        }
    }

    pub fn finish_rename(&self, notes: &Notes, keep: bool) {
        // Taken first: removing the field ends editing, which arrives here again.
        let Some((id, field)) = self.field.take() else { return };
        if keep && let Err(e) = notes.rename(id, &field.stringValue().to_string()) {
            self.failed("Couldn't rename", &e);
        }
        self.reload(notes);
    }
}
