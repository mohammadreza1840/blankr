//! The editor window: it holds the open tabs and keeps every view in step with them.
//!
//! AppKit calls back synchronously while it is being updated, so the workspace is only
//! borrowed long enough to read or change it, never across an AppKit call that might
//! re-enter.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use blankr_core::theme::{Appearance, Look};
use blankr_core::workspace::{Platform, Workspace};
use blankr_core::zoom::Zoom;
use blankr_core::{DocumentKind, editing, highlight, text::line_count};
use blankr_ui::mac::{
    Backdrop, Debounce, Glass, Prefs, after, apply_edit, data_directory, mtm, ns, post, rect, use_appearance,
};
use blankr_ui::{keys, messages, save_look, saved_look};
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSAlert, NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSModalResponseOK, NSOpenPanel,
    NSScrollView, NSScrollerStyle, NSTextAttachmentCellProtocol, NSTextView, NSTextViewDelegate, NSWindow,
    NSWindowDelegate, NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSFileWrapperWritingOptions, NSMutableAttributedString, NSNumber, NSNumberFormatter, NSNumberFormatterStyle,
    NSRange, NSSize, NSURL,
};

use super::display::Display;
use super::formatting::{self, line_at};
use super::overlays::{StatusBar, ZoomBadge};
use super::platform::{self, Content, MacPlatform};
use super::preview::Preview;
use super::sidepanel::{Model, SidePanel, Tool};
use super::tabbar::{TabBar, TabInfo};
use super::textview::TextView;
use super::{Delegate, helper};

/// Preference keys, unchanged from earlier versions.
const LINE_NUMBERS: &str = "showLineNumbers";
const COPY_LINE_BREAKS: &str = "copyPreservesLineBreaks";
const UI_SCALE: &str = "uiScale";
const READING_ZOOM: &str = "readingZoom";

/// Typing pauses this long before the session is snapshotted, as insurance against crashes.
const AUTOSAVE_DELAY: f64 = 2.0;
const HIGHLIGHT_DELAY: f64 = 0.25;

pub struct App {
    prefs: Prefs,
    pub window: Retained<NSWindow>,
    root: Retained<Backdrop>,
    glass: Glass,
    /// Behind the text, keeping it legible over glass.
    tabbar: TabBar,
    side: SidePanel,
    status: StatusBar,
    badge: ZoomBadge,
    preview: Preview,
    scroll: Retained<NSScrollView>,
    text: Retained<TextView>,
    display: Display,
    workspace: RefCell<Workspace<MacPlatform>>,
    zoom: Cell<Zoom>,
    line_numbers: Cell<bool>,
    copy_line_breaks: Cell<bool>,
    format: Cell<formatting::State>,
    /// The tab whose content the text view is showing; its text is only trusted for that tab.
    displayed: RefCell<String>,
    renaming: RefCell<Option<String>>,
    line_count: Cell<usize>,
    highlight: Debounce,
    autosave: Debounce,
}

fn editor_views(delegate: &Delegate) -> (Retained<NSScrollView>, Retained<TextView>) {
    let mtm = mtm();
    let scroll = NSTextView::scrollableTextView(mtm);
    let original = scroll
        .documentView()
        .and_then(|v| v.downcast::<NSTextView>().ok())
        .expect("a scrollable text view holds a text view");
    // SAFETY: the new view takes over the original's text container.
    let container = unsafe { original.textContainer() }.expect("a text view has a text container");
    let text = TextView::new(original.frame(), &container);
    scroll.setDocumentView(Some(&text));

    text.setRichText(true);
    text.setAllowsUndo(true);
    text.setUsesFontPanel(false);
    text.setUsesRuler(false);
    text.setAutomaticSpellingCorrectionEnabled(false);
    text.setAutomaticQuoteSubstitutionEnabled(false);
    text.setAutomaticDashSubstitutionEnabled(false);
    text.setAutomaticTextReplacementEnabled(false);
    text.setFont(Some(&platform::note_font()));
    text.setTextColor(Some(&NSColor::textColor()));
    text.setBackgroundColor(&NSColor::clearColor());
    text.setDrawsBackground(false);
    text.setInsertionPointColor(Some(&NSColor::textColor()));
    text.setTextContainerInset(NSSize::new(48.0, 40.0));
    text.setVerticallyResizable(true);
    text.setHorizontallyResizable(false);
    text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    text.setMinSize(NSSize::new(0.0, 0.0));
    text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
    container.setWidthTracksTextView(true);
    container.setContainerSize(NSSize::new(original.frame().size.width, f64::MAX));
    // SAFETY: default attributes are valid; the delegate lives as long as the program.
    unsafe {
        text.setTypingAttributes(&platform::note_attributes());
        text.setDelegate(Some(ProtocolObject::<dyn NSTextViewDelegate>::from_ref(delegate)));
    }

    // Nothing in the editor (line-number gutter included) may draw outside it.
    scroll.setClipsToBounds(true);
    scroll.setHasVerticalScroller(true);
    scroll.setHasHorizontalScroller(false);
    // No empty scroller tracks beside short files when "show scroll bars" is set to always.
    scroll.setAutohidesScrollers(true);
    scroll.setScrollerStyle(NSScrollerStyle::Overlay);
    // The window's own background shows through, solid or glass.
    scroll.setDrawsBackground(false);
    // Zoom is driven by the app (pinch included), never by the scroll view itself. The
    // limits must cover app zoom × reading zoom.
    scroll.setAllowsMagnification(false);
    scroll.setMinMagnification(0.1);
    scroll.setMaxMagnification(10.0);
    (scroll, text)
}

/// The corner radius of an ordinary window, for the glass to follow.
const WINDOW_RADIUS: f64 = 16.0;
/// The width and height of the window the first time.
const DEFAULT_SIDE: f64 = 600.0;

fn editor_window(delegate: &Delegate) -> Retained<NSWindow> {
    let mtm = mtm();
    // The content runs under the title bar, so one background covers the whole window.
    let style = NSWindowStyleMask::FullSizeContentView
        | NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: a plain titled window; it is retained here, so it must not release itself.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            // Compact and square, like a sheet of paper to jot on.
            rect(0.0, 0.0, DEFAULT_SIDE, DEFAULT_SIDE),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setTitle(&ns("blankr."));
    // The title bar and the tab bar read as one surface.
    window.setTitlebarAppearsTransparent(true);
    window.setRestorable(false);
    window.setMinSize(NSSize::new(460.0, 420.0));
    window.setDelegate(Some(ProtocolObject::<dyn NSWindowDelegate>::from_ref(delegate)));
    window.center();
    // The size and place the user leaves it in come back next time.
    let autosave = ns("editor");
    window.setFrameUsingName(&autosave);
    window.setFrameAutosaveName(&autosave);
    window
}

impl App {
    pub fn new(delegate: &Delegate) -> App {
        let prefs = Prefs::shared();
        let zoom = Zoom::new(prefs.number(UI_SCALE).unwrap_or(1.0), prefs.number(READING_ZOOM).unwrap_or(1.0));
        let workspace = Workspace::open(MacPlatform, data_directory());

        let window = editor_window(delegate);
        let display = Display::new(&window, &prefs);
        let (scroll, text) = editor_views(delegate);
        let root = Backdrop::new(None, &[]);
        window.setContentView(Some(&root));
        let glass = Glass::new(&window, &root, WINDOW_RADIUS);
        let (tabbar, side, status, badge, preview) =
            (TabBar::new(), SidePanel::new(), StatusBar::new(), ZoomBadge::new(), Preview::new());
        root.addSubview(&scroll);
        root.addSubview(&preview.view);
        root.addSubview(&status.view);
        root.addSubview(&side.view);
        root.addSubview(&tabbar.view);
        root.addSubview_positioned_relativeTo(&badge.view, NSWindowOrderingMode::Above, None);
        root.on_layout(|_| {
            super::with(App::layout);
        });

        App {
            line_numbers: Cell::new(prefs.bool(LINE_NUMBERS).unwrap_or(false)),
            copy_line_breaks: Cell::new(prefs.bool(COPY_LINE_BREAKS).unwrap_or(true)),
            prefs,
            window,
            root,
            glass,
            tabbar,
            side,
            status,
            badge,
            preview,
            scroll,
            text,
            display,
            workspace: RefCell::new(workspace),
            zoom: Cell::new(zoom),
            format: Cell::default(),
            displayed: RefCell::default(),
            renaming: RefCell::default(),
            line_count: Cell::new(0),
            highlight: Debounce::default(),
            autosave: Debounce::default(),
        }
    }

    /// Fills the window. Called once, after the app is reachable from callbacks.
    pub fn start(&self) {
        self.show_look(saved_look(&self.prefs));
        self.show_tab();
        helper::sync(&self.prefs);
    }

    // State

    fn kind(&self) -> DocumentKind {
        self.workspace.borrow().active().kind
    }

    fn scale(&self) -> f64 {
        self.zoom.get().app_scale(self.display.factor())
    }

    /// Markdown and code text also carries its own reading zoom.
    fn reading_scale(&self) -> f64 {
        self.scale() * self.zoom.get().reading
    }

    pub fn copy_preserves_line_breaks(&self) -> bool {
        self.copy_line_breaks.get()
    }

    // Layout and chrome

    fn layout(&self) {
        let size = self.root.bounds().size;
        let scale = self.scale();
        let viewer = self.kind().is_viewer();
        // Whole pixels, so hairlines stay crisp at every zoom.
        let whole = |v: f64| (v * 2.0).round() / 2.0;
        let top = whole(TabBar::height(scale));
        let side = whole(SidePanel::width(scale));
        let bottom = if viewer { whole(StatusBar::height(scale)) } else { 0.0 };
        // The title bar's height; nothing in full screen.
        let title = (size.height - self.window.contentLayoutRect().size.height).max(0.0);
        let width = (size.width - side).max(0.0);
        let height = (size.height - title - top - bottom).max(0.0);
        self.tabbar.view.setFrame(rect(0.0, title, size.width, top));
        self.tabbar.layout();
        self.side.view.setFrame(rect(width, title + top, side, (size.height - title - top).max(0.0)));
        self.side.layout();
        let editor = rect(0.0, title + top, width, height);
        if self.scroll.frame() != editor {
            self.scroll.setFrame(editor);
        }
        self.preview.view.setFrame(editor);
        self.status.view.setHidden(!viewer);
        self.status.view.setFrame(rect(0.0, title + top + height, width, bottom));
        if viewer {
            self.status.layout();
        }
    }

    fn refresh_tabs(&self) {
        // Rebuilding the tabs would throw away the field being typed into.
        if self.renaming.borrow().is_some() {
            return;
        }
        let tabs = {
            let workspace = self.workspace.borrow();
            workspace
                .tabs()
                .iter()
                .map(|t| TabInfo {
                    id: t.id.clone(),
                    title: t.title(),
                    custom_title: t.custom_title.clone(),
                    path: t.file.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    selected: t.id == workspace.selected_id(),
                })
                .collect()
        };
        self.tabbar.show(tabs, self.scale());
    }

    fn refresh_side(&self) {
        let model = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            Model {
                kind: tab.kind,
                editing: tab.editing,
                wraps: tab.wraps,
                format: self.format.get(),
                line_numbers: self.line_numbers.get(),
                copy_line_breaks: self.copy_line_breaks.get(),
                reading: self.zoom.get().reading,
                scale: self.scale(),
            }
        };
        self.side.show(&model);
    }

    fn refresh_status(&self) {
        let (kind, editing, path) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.kind, tab.editing, tab.file.as_ref().map(|p| p.to_string_lossy().into_owned()))
        };
        if !kind.is_viewer() {
            return;
        }
        let mode = match (kind, editing) {
            (DocumentKind::Markdown, true) => "Editing source",
            (DocumentKind::Markdown, false) => "Preview",
            (_, true) => "Editing",
            (_, false) => "Read-only",
        };
        let lines = self.line_count.get();
        let count = NSNumberFormatter::localizedStringFromNumber_numberStyle(
            &NSNumber::new_usize(lines),
            NSNumberFormatterStyle::DecimalStyle,
        );
        let plural = if lines == 1 { "" } else { "s" };
        let left = format!("{}  \u{00B7}  {count} line{plural}", kind.display_name());
        self.status.show(&left, mode, path.as_deref(), self.scale());
    }

    /// Redraws everything around the text and applies the zoom.
    fn refresh(&self) {
        self.refresh_tabs();
        self.refresh_side();
        self.refresh_status();
        self.layout();
        self.apply_magnification();
    }

    /// Zoom is scroll-view magnification, so text is re-rendered sharp at every scale.
    fn apply_magnification(&self) {
        let target = if self.kind().is_viewer() { self.reading_scale() } else { self.scale() };
        if (self.scroll.magnification() - target).abs() > 1e-6 {
            // Zoom around the top-left of what's visible, so the text being read stays put.
            let origin = self.scroll.documentVisibleRect().origin;
            self.scroll.setMagnification_centeredAtPoint(target, origin);
        }
        if let Some(ruler) = self.text.ruler() {
            ruler.set_zoom(target);
        }
        self.preview.set_zoom(self.reading_scale());
    }

    // Text

    /// Takes the live text back from the text view.
    fn flush(&self) {
        let Some(storage) = (unsafe { self.text.textStorage() }) else { return };
        let id = self.displayed.borrow().clone();
        let copy: Content = Retained::into_super(NSMutableAttributedString::from_attributed_nsstring(&storage));
        self.workspace.borrow_mut().set_active_content(&id, copy);
    }

    fn configure_text(&self) {
        let (kind, editable, wraps) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.kind, tab.editable(), tab.wraps)
        };
        self.text.configure(kind, editable, wraps, self.line_numbers.get());
        if let Some(ruler) = self.text.ruler() {
            ruler.set_zoom(self.scroll.magnification());
        }
    }

    /// Loads the selected tab into the text view.
    fn show_tab(&self) {
        let (id, kind, content) = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            (tab.id.clone(), tab.kind, tab.content.clone())
        };
        self.highlight.cancel();
        // Until the new text is in place, the view belongs to no tab.
        self.displayed.borrow_mut().clear();
        self.line_count.set(line_count(&self.workspace.borrow().platform.plain_text(&content)));
        self.refresh();
        self.update_preview();
        self.configure_text();
        if let Some(storage) = unsafe { self.text.textStorage() } {
            storage.setAttributedString(&content);
        }
        let start = NSRange::new(0, 0);
        self.text.setSelectedRange(start);
        self.text.scrollRangeToVisible(start);
        let typing = if kind.is_viewer() {
            platform::code_attributes()
        } else if content.length() > 0 {
            // SAFETY: index 0 exists.
            unsafe { content.attributesAtIndex_effectiveRange(0, std::ptr::null_mut()) }
        } else {
            platform::note_attributes()
        };
        // SAFETY: attribute values of the expected types.
        unsafe { self.text.setTypingAttributes(&typing) };
        // Undo history belongs to the text that was just swapped out.
        if let Some(undo) = self.text.undoManager() {
            undo.removeAllActions();
        }
        *self.displayed.borrow_mut() = id;
        if let Some(ruler) = self.text.ruler() {
            ruler.invalidate();
        }
        if kind.is_viewer() {
            self.schedule_highlight(0.0);
        }
        self.update_format_state();
        after(0.0, || {
            super::with(|app| {
                // Each tab opens at its top, even if layout was still settling.
                app.text.scroll_to_start();
                app.refocus();
            });
        });
    }

    /// Colors code after a short pause. A newer request, or a tab switch, replaces it.
    fn schedule_highlight(&self, delay: f64) {
        self.highlight.schedule(delay, || {
            super::with(App::highlight_now);
        });
    }

    fn highlight_now(&self) {
        let Some(language) = self.kind().source_language() else { return };
        let Some(storage) = (unsafe { self.text.textStorage() }) else { return };
        let text = storage.string().to_string();
        self.line_count.set(line_count(&text));
        let tokens = highlight::highlight(&text, language).unwrap_or_default();
        platform::apply_highlighting(&tokens, &storage);
        // SAFETY: attribute values of the expected types.
        unsafe { self.text.setTypingAttributes(&platform::code_attributes()) };
        self.refresh_status();
    }

    fn update_preview(&self) {
        let shown = {
            let workspace = self.workspace.borrow();
            let tab = workspace.active();
            tab.shows_preview().then(|| {
                (
                    tab.id.clone(),
                    workspace.platform.plain_text(&tab.content),
                    tab.file.as_ref().and_then(|f| f.parent()).map(PathBuf::from),
                )
            })
        };
        // The preview is see-through, so the text under it is taken off screen.
        self.scroll.setHidden(shown.is_some());
        match shown {
            Some((id, source, folder)) => {
                self.preview.show(&id, &source, folder.as_deref(), self.reading_scale());
                // In the preview the web view owns the keyboard (scrolling, copying).
                if let Some(web) = self.preview.web_view() {
                    self.window.makeFirstResponder(Some(&web));
                }
            }
            None => self.preview.hide(),
        }
    }

    pub fn refocus(&self) {
        if !self.preview.is_visible() && self.renaming.borrow().is_none() {
            self.window.makeFirstResponder(Some(&self.text));
        }
    }

    pub fn text_changed(&self) {
        let (first, viewer) = {
            let mut workspace = self.workspace.borrow_mut();
            let first = workspace.mark_edited();
            (first, workspace.active().kind.is_viewer())
        };
        if let Some(ruler) = self.text.ruler() {
            ruler.invalidate();
        }
        if viewer {
            self.schedule_highlight(HIGHLIGHT_DELAY);
        }
        if first {
            self.refresh_tabs();
        }
        self.autosave.schedule(AUTOSAVE_DELAY, || {
            super::with(App::snapshot);
        });
    }

    pub fn selection_changed(&self) {
        // Deferred: AppKit reports this in the middle of its own updates.
        after(0.0, || {
            super::with(App::update_format_state);
        });
    }

    fn update_format_state(&self) {
        let previous = self.format.get();
        let state = formatting::state(&self.text, previous);
        if state != previous {
            self.format.set(state);
            self.refresh_side();
        }
    }

    /// Return in code keeps the indentation; in notes it continues lists. Returns true
    /// when handled here.
    pub fn insert_newline(&self) -> bool {
        let selection = self.text.selectedRange();
        let text = self.text.string();
        let (range, line) = line_at(&text, selection.location);
        let edit = if self.kind().is_viewer() {
            let before = text.substringWithRange(NSRange::new(range.location, selection.location - range.location));
            Some(editing::code_newline(&before.to_string(), selection.location, selection.length))
        } else if text.length() > 0 {
            editing::note_newline(&line, range.location, selection.location, selection.length)
        } else {
            None
        };
        let Some(edit) = edit else { return false };
        apply_edit(&self.text, &edit);
        self.text.scrollRangeToVisible(NSRange::new(edit.caret, 0));
        true
    }

    // Tabs

    pub fn new_tab(&self) {
        self.finish_rename();
        self.flush();
        self.workspace.borrow_mut().add_tab();
        self.show_tab();
        self.tabbar.reveal_selected();
    }

    /// A single click selects after a moment, so it doesn't redraw the tab a double click
    /// is about to rename.
    pub fn tab_clicked(&self, id: &str, rename: bool) {
        let id = id.to_owned();
        if rename {
            self.tabbar.click.cancel();
            if self.renaming.borrow().as_deref() == Some(&id) {
                return;
            }
            self.finish_rename();
            *self.renaming.borrow_mut() = Some(id.clone());
            self.tabbar.begin_rename(&id);
        } else {
            self.tabbar.click.schedule(0.22, move || {
                super::with(|app| app.select_tab(&id));
            });
        }
    }

    fn select_tab(&self, id: &str) {
        self.finish_rename();
        if self.workspace.borrow().selected_id() == id {
            return;
        }
        self.flush();
        if self.workspace.borrow_mut().select(id) {
            self.show_tab();
        }
    }

    pub fn rename_draft(&self, draft: &str) {
        let id = self.renaming.borrow().clone();
        if let Some(id) = id {
            self.workspace.borrow_mut().set_title_draft(&id, draft);
        }
    }

    pub fn finish_rename(&self) {
        let Some(id) = self.renaming.borrow_mut().take() else { return };
        self.workspace.borrow_mut().commit_title(&id);
        self.tabbar.invalidate();
        self.refresh_tabs();
        self.refocus();
    }

    pub fn close_tab(&self, id: &str) {
        self.tabbar.click.cancel();
        self.finish_rename();
        self.flush();
        let before = self.workspace.borrow().selected_id().to_owned();
        let result = self.workspace.borrow_mut().close(id);
        if let Err(error) = result {
            self.alert(
                &format!("blankr. couldn't save \u{201C}{}\u{201D}.", error.title),
                "The tab was left open so nothing is lost.",
            );
            return;
        }
        let changed = self.workspace.borrow().selected_id() != before;
        if changed {
            self.show_tab();
        } else {
            self.refresh_tabs();
        }
    }

    pub fn open_files(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.finish_rename();
        self.flush();
        let failed = self.workspace.borrow_mut().open_files(paths);
        if failed.len() < paths.len() {
            self.show_tab();
            self.tabbar.reveal_selected();
        }
        for path in failed {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.alert(
                &format!("blankr. couldn't open \u{201C}{name}\u{201D}."),
                "blankr. shows notes, Markdown and code. This file isn't text it can read (it may be an image, \
                 archive or other binary file).",
            );
        }
    }

    pub fn present_open_panel(&self) {
        let panel = NSOpenPanel::openPanel(mtm());
        panel.setAllowsMultipleSelection(true);
        panel.setCanChooseDirectories(false);
        panel.setCanChooseFiles(true);
        panel.setMessage(Some(&ns("Open notes, Markdown or code")));
        if panel.runModal() == NSModalResponseOK {
            let paths: Vec<PathBuf> =
                panel.URLs().iter().filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect();
            self.open_files(&paths);
        }
    }

    fn present_attachment_panel(&self) {
        if self.workspace.borrow().active().kind != DocumentKind::Note {
            return;
        }
        let panel = NSOpenPanel::openPanel(mtm());
        panel.setAllowsMultipleSelection(true);
        panel.setCanChooseDirectories(false);
        panel.setCanChooseFiles(true);
        panel.setMessage(Some(&ns("Attach images or files to this note")));
        panel.setPrompt(Some(&ns("Attach")));
        if panel.runModal() == NSModalResponseOK {
            for url in panel.URLs() {
                if let Some(path) = url.path() {
                    let path = PathBuf::from(path.to_string());
                    if let Err(error) = self.text.attach_file(&path) {
                        self.alert("blankr. couldn't attach this file.", &error.to_string());
                    }
                }
            }
            self.refocus();
        }
    }

    /// An attachment stays embedded in the note; opening exports a separate copy.
    pub fn open_attachment(&self, cell: &ProtocolObject<dyn NSTextAttachmentCellProtocol>) {
        // SAFETY: AppKit supplied the cell belonging to the double-clicked attachment.
        let Some(wrapper) = (unsafe { cell.attachment() }).and_then(|a| a.fileWrapper()) else { return };
        let name = wrapper.preferredFilename().map(|n| n.to_string()).unwrap_or_else(|| "Attachment".to_owned());
        let name = blankr_core::naming::sanitized_file_name(Some(&name)).unwrap_or_else(|| "Attachment".to_owned());
        let directory = data_directory().join("opened-attachments").join(blankr_core::session::new_id());
        let open = || -> Result<(), String> {
            std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
            let path = directory.join(name);
            let url = NSURL::fileURLWithPath(&ns(&path.to_string_lossy()));
            wrapper
                .writeToURL_options_originalContentsURL_error(&url, NSFileWrapperWritingOptions::Atomic, None)
                .map_err(|e| e.localizedDescription().to_string())?;
            if NSWorkspace::sharedWorkspace().openURL(&url) {
                Ok(())
            } else {
                Err("No application could open this attachment.".to_owned())
            }
        };
        if let Err(error) = open() {
            self.alert("blankr. couldn't open this attachment.", &error);
        }
    }

    /// Shown as a sheet, so the message appears where the user is looking.
    fn alert(&self, message: &str, detail: &str) {
        let (message, detail) = (message.to_owned(), detail.to_owned());
        // Deferred so it also works for files opened before the window is on screen.
        after(0.0, move || {
            super::with(|app| {
                let alert = NSAlert::new(mtm());
                alert.setMessageText(&ns(&message));
                alert.setInformativeText(&ns(&detail));
                if app.window.isVisible() {
                    alert.beginSheetModalForWindow_completionHandler(&app.window, None);
                } else {
                    alert.runModal();
                }
            });
        });
    }

    // Saving

    /// Saves every tab to disk and records the open tabs for the next launch.
    pub fn save_all(&self) {
        self.autosave.cancel();
        self.flush();
        if let Err(error) = self.workspace.borrow_mut().save_all_for_termination() {
            eprintln!("blankr. could not record the session: {error}");
        }
    }

    /// Crash insurance that never touches the user's files.
    pub fn snapshot(&self) {
        self.autosave.cancel();
        self.flush();
        if let Err(error) = self.workspace.borrow().save_session() {
            eprintln!("blankr. could not record the session: {error}");
        }
    }

    // Commands

    pub fn run(&self, tool: Tool) {
        let format = |change: fn(&NSTextView)| {
            change(&self.text);
            self.update_format_state();
            self.refocus();
        };
        use objc2_app_kit::NSTextAlignment as Align;
        match tool {
            Tool::Bold => format(formatting::toggle_bold),
            Tool::Italic => format(formatting::toggle_italic),
            Tool::Underline => format(formatting::toggle_underline),
            Tool::Larger => format(|v| formatting::adjust_font_size(v, 1.0)),
            Tool::Smaller => format(|v| formatting::adjust_font_size(v, -1.0)),
            Tool::AlignLeft => format(|v| formatting::set_alignment(v, Align::Left)),
            Tool::AlignCenter => format(|v| formatting::set_alignment(v, Align::Center)),
            Tool::AlignRight => format(|v| formatting::set_alignment(v, Align::Right)),
            Tool::Checklist => format(formatting::insert_checklist),
            Tool::NumberedList => format(formatting::toggle_numbered),
            Tool::Attach => self.present_attachment_panel(),
            Tool::LineNumbers => self.toggle_line_numbers(),
            Tool::Preview => self.set_editing(false),
            Tool::Source => self.set_editing(true),
            Tool::ToggleEditing => {
                let editing = self.workspace.borrow().active().editing;
                self.set_editing(!editing);
            }
            Tool::ZoomIn => self.zoom_step(true),
            Tool::ZoomOut => self.zoom_step(false),
            Tool::ResetReading => self.zoom_reset(),
            Tool::Wrap => {
                let wraps = self.workspace.borrow().active().wraps;
                if self.workspace.borrow_mut().set_wraps(!wraps) {
                    self.apply_mode();
                }
            }
            Tool::Panel => self.show_panel(),
            Tool::Appearance => self.side.show_appearance_menu(),
        }
    }

    /// Re-applies the tab's mode without reloading its text, keeping selection and undo.
    fn apply_mode(&self) {
        self.refresh();
        self.configure_text();
        self.update_preview();
    }

    fn set_editing(&self, editing: bool) {
        self.flush();
        if !self.workspace.borrow_mut().set_editing(editing) {
            return;
        }
        self.apply_mode();
        if editing {
            self.refocus();
        }
    }

    pub fn toggle_line_numbers(&self) {
        let on = !self.line_numbers.get();
        self.line_numbers.set(on);
        self.prefs.set_bool(LINE_NUMBERS, on);
        self.apply_mode();
    }

    pub fn toggle_copy_line_breaks(&self) {
        let on = !self.copy_line_breaks.get();
        self.copy_line_breaks.set(on);
        self.prefs.set_bool(COPY_LINE_BREAKS, on);
        self.refresh_side();
    }

    pub fn appearance(&self) -> Appearance {
        saved_look(&self.prefs).appearance
    }

    /// Shows a look chosen here or in the panel.
    pub fn show_look(&self, look: Look) {
        use_appearance(look.appearance);
        self.glass.set(look.transparency);
    }

    /// Saves a theme chosen in the editor and shows it here and in the panel.
    pub fn choose_appearance(&self, appearance: Appearance) {
        let look = Look { appearance, ..saved_look(&self.prefs) };
        save_look(&self.prefs, look);
        self.show_look(look);
        post(messages::LOOK_FROM_EDITOR, &look.message());
    }

    pub fn refresh_glass(&self) {
        self.glass.refresh();
    }

    pub fn toggle_info(&self) {
        self.side.toggle_info();
    }

    pub fn show_panel(&self) {
        helper::show_panel(&self.prefs);
    }

    pub fn runs_in_background(&self) -> bool {
        self.prefs.bool(keys::RUN_IN_BACKGROUND).unwrap_or(false)
    }

    pub fn toggle_background(&self) {
        helper::set_enabled(&self.prefs, !self.runs_in_background());
    }

    // Zoom

    /// Applies a zoom change, remembers it and shows the new level.
    fn change_zoom(&self, change: impl FnOnce(&mut Zoom, bool)) {
        let before = self.zoom.get();
        let mut zoom = before;
        change(&mut zoom, self.kind().is_viewer());
        if zoom == before {
            return;
        }
        self.zoom.set(zoom);
        self.prefs.set_number(UI_SCALE, zoom.ui_scale);
        self.prefs.set_number(READING_ZOOM, zoom.reading);
        self.refresh();
        let value = if zoom.reading != before.reading { zoom.reading } else { zoom.ui_scale };
        let scale = self.scale();
        let width = self.root.bounds().size.width;
        self.badge.flash(Zoom::percent(value), scale, width, 48.0 * scale);
    }

    pub fn zoom_step(&self, zoom_in: bool) {
        self.change_zoom(|zoom, reading| zoom.step(reading, zoom_in));
    }

    pub fn zoom_reset(&self) {
        self.change_zoom(|zoom, reading| zoom.reset(reading));
    }

    pub fn pinch(&self, magnification: f64, ended: bool) {
        self.change_zoom(|zoom, reading| zoom.pinch(reading, magnification, ended));
    }

    // Displays

    pub fn screen_changed(&self) {
        self.display.screen_changed();
    }

    pub fn adapt_to_screen(&self, proportionally: bool) {
        self.display.adapt(&self.window, proportionally);
        self.refresh();
    }

    /// Whether zoom keys and pinches aimed at `window` belong to the editor. Sheets,
    /// alerts, popovers and panels keep their own.
    pub fn takes_zoom_events(&self, window: Option<&NSWindow>) -> bool {
        let application = NSApplication::sharedApplication(mtm());
        application.modalWindow().is_none()
            && window.is_some_and(|w| std::ptr::eq(w, &*self.window))
            && self.window.attachedSheet().is_none()
    }

    #[cfg(feature = "test-hooks")]
    pub fn test_snapshot(&self, path: &str) {
        if let Some(view) = self.window.contentView() {
            blankr_ui::mac::snapshot(&view, path);
        }
    }

    pub fn show_window(&self) {
        if blankr_ui::mac::underneath() {
            self.window.setLevel(-1);
            self.window.orderFront(None);
        } else if !blankr_ui::mac::offscreen() {
            self.window.makeKeyAndOrderFront(None);
        }
    }
}
