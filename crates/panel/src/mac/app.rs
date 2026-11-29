//! The helper's state and what ties its parts together.

use std::cell::{Cell, OnceCell, RefCell};

use blankr_core::VERSION;
use blankr_core::tools::{Id, Note, Tool};
use blankr_store::privacy::{self, TextRules};
use blankr_store::{Clipboard, Hotkey, Notes, Settings, Tab, now};
use blankr_ui::mac::{Prefs, after, data_directory, editor_id, mtm, ns, observe, post, rect, symbol, timer};
use blankr_ui::{PANEL_SUFFIX, keys, messages};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{Message, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSApplication, NSBundleImageExtension, NSControlStateValueOn, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSFontWeightRegular, NSImage, NSMenu, NSMenuItem, NSRunningApplication,
    NSStatusBar, NSStatusItem, NSView, NSWindow,
};
use objc2_foundation::{NSBundle, NSPoint, NSProcessInfo, NSSize, NSTimer};

use super::Delegate;
use super::history::HistoryView;
use super::hotkeys::Hotkeys;
use super::notes::NotesView;
use super::other::OtherView;
use super::pasteboard::Monitor;
use super::settings::SettingsView;
use super::system;
use super::tools;
use super::window::{PanelWindow, menu_bar_edit_commands};

const POLL_SECONDS: f64 = 0.5;
const MENU_BAR_ICON: f64 = 20.0;
const HOUSEKEEPING_SECONDS: f64 = 3600.0;
const SHOW_CLIPBOARD_HOTKEY: u32 = 1;
const SHOW_NOTES_HOTKEY: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Notes,
    Clipboard,
    Other,
    Settings,
}

impl Page {
    fn of(tab: Tab) -> Page {
        match tab {
            Tab::Notes => Page::Notes,
            Tab::Clipboard => Page::Clipboard,
            Tab::Other => Page::Other,
        }
    }

    /// The tab to remember; settings are not one.
    fn tab(self) -> Option<Tab> {
        match self {
            Page::Notes => Some(Tab::Notes),
            Page::Clipboard => Some(Tab::Clipboard),
            Page::Other => Some(Tab::Other),
            Page::Settings => None,
        }
    }
}

/// Which shortcut is being recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Clipboard,
    Notes,
}

/// What choosing a history entry should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Copy, and paste too if the user asked for that in settings.
    Standard,
    Copy,
    Paste,
    PastePlain,
}

/// The panel and its pages, built the first time it is opened.
pub struct Ui {
    pub window: PanelWindow,
    pub notes: NotesView,
    pub history: HistoryView,
    pub other: OtherView,
    pub settings: SettingsView,
}

pub struct App {
    delegate: Retained<Delegate>,
    prefs: Prefs,
    pub notes: Notes,
    pub history: RefCell<Clipboard>,
    settings: RefCell<Settings>,
    rules: RefCell<TextRules>,
    status: Retained<NSStatusItem>,
    ui: OnceCell<Ui>,
    page: Cell<Page>,
    monitor: Monitor,
    polling: RefCell<Option<Retained<NSTimer>>>,
    hotkeys: Hotkeys,
    /// Shortcuts another program already holds.
    taken: RefCell<Vec<Shortcut>>,
    recording: Cell<Option<Shortcut>>,
    ignore_next: Cell<bool>,
    /// A file chooser is open, so the panel's keyboard commands are off.
    modal: Cell<bool>,
    tools: Vec<Box<dyn Tool>>,
    /// Why a utility could not be switched on, until it is tried again.
    tool_notes: RefCell<Vec<(Id, Note)>>,
}

/// What the command line asked to show: `--show <tab or "">`.
fn requested_tab() -> Option<String> {
    let arguments: Vec<String> = NSProcessInfo::processInfo().arguments().iter().map(|a| a.to_string()).collect();
    let at = arguments.iter().position(|a| a == "--show")?;
    Some(arguments.get(at + 1).cloned().unwrap_or_default())
}

fn another_instance() -> bool {
    let id = ns(&format!("{}{PANEL_SUFFIX}", editor_id()));
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).count() > 1
}

/// The application's own icon. Its artwork has a margin, so the picture is drawn a
/// little larger than the other menu bar symbols to look the same size.
fn menu_bar_icon() -> Option<Retained<NSImage>> {
    let icon = NSBundle::mainBundle().imageForResource(&ns("AppIcon"));
    // Unbundled development builds have no icon of their own.
    // SAFETY: AppKit's weight constant.
    let icon = icon.or_else(|| symbol("list.clipboard", 15.0, unsafe { NSFontWeightRegular }))?;
    icon.setSize(NSSize::new(MENU_BAR_ICON, MENU_BAR_ICON));
    Some(icon)
}

fn report(what: &str, error: &blankr_store::Error) {
    let alert = NSAlert::new(mtm());
    alert.setMessageText(&ns(what));
    alert.setInformativeText(&ns(&format!("{error}\nNothing was changed or deleted.")));
    NSApplication::sharedApplication(mtm()).activate();
    alert.runModal();
}

impl App {
    /// Decides whether the helper should run at all, and opens its data.
    pub fn launch(delegate: &Delegate) -> Option<App> {
        let prefs = Prefs::shared();
        if another_instance() {
            post(messages::SHOW_PANEL, &requested_tab().unwrap_or_default());
            return None;
        }
        // Started at login after being switched off: tidy up and leave.
        if prefs.bool(keys::RUN_IN_BACKGROUND) != Some(true) && requested_tab().is_none() {
            let _ = system::set_open_at_login(false);
            return None;
        }
        let directory = data_directory().join("Panel");
        let notes = match Notes::open(&directory) {
            Ok(notes) => notes,
            Err(e) => {
                report("Blankr. couldn't open your quick notes.", &e);
                return None;
            }
        };
        let history = match Clipboard::open(&directory) {
            Ok(history) => history,
            Err(e) => {
                report("Blankr. couldn't open the clipboard history.", &e);
                return None;
            }
        };
        let settings = notes.settings().unwrap_or_default();
        let page = Page::of(settings.tab);
        let status = NSStatusBar::systemStatusBar().statusItemWithLength(objc2_app_kit::NSSquareStatusItemLength);
        Some(App {
            delegate: delegate.retain(),
            prefs,
            notes,
            history: RefCell::new(history),
            rules: RefCell::new(TextRules::new(&settings)),
            settings: RefCell::new(settings),
            status,
            ui: OnceCell::new(),
            page: Cell::new(page),
            monitor: Monitor::new(),
            polling: RefCell::new(None),
            hotkeys: Hotkeys::default(),
            taken: RefCell::new(Vec::new()),
            recording: Cell::new(None),
            ignore_next: Cell::new(false),
            modal: Cell::new(false),
            tools: tools::all(),
            tool_notes: RefCell::new(Vec::new()),
        })
    }

    pub fn start(&self) {
        self.prefs.set_string(keys::PANEL_VERSION, VERSION);
        self.install_status_item();
        menu_bar_edit_commands();
        self.register_hotkeys();
        self.update_polling();
        self.housekeeping();
        timer(HOUSEKEEPING_SECONDS, true, || {
            super::with(App::housekeeping);
        });
        observe(messages::SHOW_PANEL, |tab| {
            super::with(|app| app.show_named(&tab));
        });
        observe(messages::QUIT_PANEL, |reason| {
            super::with(|app| {
                if reason == "disabled" {
                    let _ = system::set_open_at_login(false);
                }
                app.quit();
            });
        });
        blankr_ui::mac::on_display_options_changed(|| {
            super::with(|app| app.refresh_glass());
        });
        #[cfg(feature = "test-hooks")]
        observe("testAppearance", |value| blankr_ui::mac::force_appearance(value == "dark"));
        #[cfg(feature = "test-hooks")]
        observe("testGlass", |value| {
            super::with(|app| app.choose_transparency(value.parse().unwrap_or(0)));
        });
        #[cfg(feature = "test-hooks")]
        observe("testKey", |key| {
            super::with(|app| app.test_key(&key));
        });
        #[cfg(feature = "test-hooks")]
        observe("testExitKeys", |held| tools::cleaning::test_exit_keys(held == "1"));
        if let Some(tab) = requested_tab() {
            // After launching has settled, so the panel can take the keyboard.
            after(0.1, move || {
                super::with(|app| app.show_named(&tab));
            });
        }
    }

    fn housekeeping(&self) {
        let settings = self.settings();
        if let Err(e) = self.history.borrow().trim(&settings, now()) {
            eprintln!("Blankr: trimming history failed: {e}");
        }
        if let Err(e) = self.notes.back_up_if_due() {
            eprintln!("Blankr: backing up notes failed: {e}");
        }
        self.refresh_history();
    }

    pub fn flush(&self) {
        if let Some(ui) = self.ui.get() {
            ui.notes.flush(&self.notes);
        }
    }

    pub fn will_quit(&self) {
        // Input and sleep go back to normal before anything else.
        for tool in &self.tools {
            tool.stop();
        }
        self.flush();
        if self.settings().clear_on_quit
            && let Err(e) = self.history.borrow().clear(false)
        {
            eprintln!("Blankr: clearing history failed: {e}");
        }
    }

    pub fn quit(&self) {
        NSApplication::sharedApplication(mtm()).terminate(None);
    }

    /// Stops running in the menu bar altogether, until the editor switches it on again.
    pub fn disable_background(&self) {
        self.flush();
        self.prefs.set_bool(keys::RUN_IN_BACKGROUND, false);
        let _ = system::set_open_at_login(false);
        post(messages::BACKGROUND_CHANGED, "");
        self.quit();
    }

    pub fn open_editor(&self) {
        self.flush();
        system::open_editor();
    }

    // Settings

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// Changes, saves and applies the settings.
    pub fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings();
        let mut after_change = before.clone();
        change(&mut after_change);
        if before == after_change {
            return;
        }
        if let Err(e) = self.notes.save_settings(&after_change) {
            eprintln!("Blankr: saving settings failed: {e}");
        }
        *self.rules.borrow_mut() = TextRules::new(&after_change);
        *self.settings.borrow_mut() = after_change.clone();
        if (before.clipboard_hotkey, before.notes_hotkey)
            != (after_change.clipboard_hotkey.clone(), after_change.notes_hotkey.clone())
        {
            self.register_hotkeys();
        }
        if (before.clipboard_enabled, before.paused) != (after_change.clipboard_enabled, after_change.paused) {
            self.update_polling();
        }
        if (before.max_items, before.keep_days) != (after_change.max_items, after_change.keep_days) {
            let _ = self.history.borrow().trim(&after_change, now());
        }
        self.update_status_icon();
        self.refresh_history();
    }

    /// How see-through both programs' windows are, from 0 (solid) to 100.
    pub fn transparency(&self) -> u8 {
        self.prefs.number(keys::GLASS_TRANSPARENCY).unwrap_or(0.0).clamp(0.0, 100.0) as u8
    }

    /// Saves the choice and shows it at once, here and in the editor.
    pub fn choose_transparency(&self, percent: u8) {
        self.prefs.set_number(keys::GLASS_TRANSPARENCY, f64::from(percent.min(100)));
        self.apply_transparency();
        post(messages::APPEARANCE_CHANGED, &percent.min(100).to_string());
    }

    fn apply_transparency(&self) {
        if let Some(ui) = self.ui.get() {
            ui.window.set_transparency(self.transparency());
        }
    }

    pub fn refresh_glass(&self) {
        if let Some(ui) = self.ui.get() {
            ui.window.refresh_glass();
        }
        // The settings page says when macOS is keeping windows solid.
        self.refresh_settings();
    }

    pub fn toggle_pause(&self) {
        self.change_settings(|s| s.paused = !s.paused);
        self.refresh_settings();
    }

    pub fn ignore_next_copy(&self) {
        self.ignore_next.set(true);
        self.refresh_settings();
    }

    pub fn ignoring_next_copy(&self) -> bool {
        self.ignore_next.get()
    }

    pub fn refresh_settings(&self) {
        if self.page.get() == Page::Settings
            && let Some(ui) = self.ui.get()
        {
            ui.settings.rebuild(self);
        }
    }

    pub fn set_modal(&self, modal: bool) {
        self.modal.set(modal);
        if !modal && let Some(ui) = self.ui.get() {
            ui.window.take_keyboard();
        }
    }

    // Clipboard

    fn update_polling(&self) {
        let settings = self.settings();
        let wanted = settings.clipboard_enabled && !settings.paused;
        let mut polling = self.polling.borrow_mut();
        match (wanted, polling.is_some()) {
            (true, false) => {
                // Whatever is on the clipboard already was copied before recording began.
                self.monitor.skip_current();
                let new = timer(POLL_SECONDS, true, || {
                    super::with(App::poll);
                });
                // Lets the system group these wake-ups with others to save power.
                new.setTolerance(POLL_SECONDS / 2.0);
                *polling = Some(new);
            }
            (false, true) => {
                if let Some(old) = polling.take() {
                    old.invalidate();
                }
            }
            _ => {}
        }
    }

    fn poll(&self) {
        if !self.monitor.changed() {
            return;
        }
        if self.ignore_next.replace(false) {
            self.refresh_settings();
            return;
        }
        let settings = self.settings();
        let Some(clip) = self.monitor.read(&settings) else { return };
        if privacy::TextRules::check(&self.rules.borrow(), &clip.text).is_some() {
            return;
        }
        let added = {
            let mut history = self.history.borrow_mut();
            let added = history.add(&clip, now());
            if matches!(added, Ok(Some(_))) {
                let _ = history.trim(&settings, now());
            }
            added
        };
        match added {
            Ok(Some(_)) => self.show_new_copy(),
            Ok(None) => {}
            Err(e) => eprintln!("Blankr: recording a copy failed: {e}"),
        }
    }

    pub fn clipboard_denied(&self) -> bool {
        self.monitor.denied()
    }

    pub fn clipboard_asks(&self) -> bool {
        self.monitor.asks()
    }

    /// Puts a new copy in view. While the panel sits open beside other work, the
    /// selection follows the latest copy.
    fn show_new_copy(&self) {
        if let Some(ui) = self.ui.get()
            && !ui.window.has_keyboard()
        {
            ui.history.deselect();
        }
        self.refresh_history();
    }

    pub fn refresh_history(&self) {
        if self.page.get() == Page::Clipboard
            && let Some(ui) = self.ui.get()
            && ui.window.visible()
        {
            ui.history.refresh(self);
        }
    }

    pub fn choose(&self, id: i64, choice: Choice) {
        let contents = match self.history.borrow().contents(id) {
            Ok(contents) if !contents.is_empty() => contents,
            _ => return,
        };
        self.monitor.write(&contents, choice == Choice::PastePlain);
        let _ = self.history.borrow().touch(id, now());
        self.refresh_history();
        let paste = match choice {
            Choice::Standard => self.settings().paste_automatically,
            Choice::Copy => false,
            Choice::Paste | Choice::PastePlain => true,
        };
        let pasting = paste && system::accessibility_trusted(true);
        if let Some(ui) = self.ui.get() {
            ui.history.say(if pasting { "Pasted" } else { "Copied" });
            if pasting {
                // The panel stays open; the app you were in takes the keyboard back.
                ui.window.give_back_keyboard();
            }
        }
        if pasting {
            // Once that app has the keyboard again.
            after(0.15, system::paste);
        }
    }

    pub fn delete_item(&self, id: i64) {
        if let Err(e) = self.history.borrow().delete(id) {
            eprintln!("Blankr: deleting failed: {e}");
        }
        self.refresh_history();
    }

    pub fn toggle_pin(&self, id: i64, pinned: bool) {
        if let Ok(false) = self.history.borrow().set_pinned(id, !pinned) {
            // Every shortcut letter is in use.
            system::beep();
        }
        self.refresh_history();
    }

    pub fn clear_history(&self, everything: bool) {
        if let Err(e) = self.history.borrow().clear(everything) {
            eprintln!("Blankr: clearing history failed: {e}");
        }
        self.refresh_history();
    }

    // Utilities

    fn tool(&self, id: Id) -> Option<&dyn Tool> {
        self.tools.iter().find(|t| t.id() == id).map(|t| &**t)
    }

    pub fn tool_on(&self, id: Id) -> bool {
        self.tool(id).is_some_and(Tool::is_on)
    }

    pub fn tool_note(&self, id: Id) -> Option<Note> {
        self.tool_notes.borrow().iter().find(|(t, _)| *t == id).map(|(_, note)| note.clone())
    }

    pub fn set_tool(&self, id: Id, on: bool) {
        let Some(tool) = self.tool(id) else { return };
        self.tool_notes.borrow_mut().retain(|(t, _)| *t != id);
        if !on {
            tool.stop();
        } else if let Err(note) = tool.start(&self.settings().tool_choices) {
            self.tool_notes.borrow_mut().push((id, note));
        }
        self.tools_changed();
    }

    pub fn set_tool_choice(&self, key: &str, value: u32) {
        self.change_settings(|s| {
            s.tool_choices.insert(key.to_owned(), value);
        });
        self.tools_changed();
    }

    /// A utility was switched, by the user or by itself.
    pub fn tools_changed(&self) {
        self.update_status_icon();
        if self.page.get() == Page::Other
            && let Some(ui) = self.ui.get()
        {
            ui.other.rebuild(self);
        }
    }

    // Shortcuts

    fn register_hotkeys(&self) {
        let settings = self.settings();
        let wanted: [(u32, Shortcut, Option<Hotkey>); 2] = [
            (SHOW_CLIPBOARD_HOTKEY, Shortcut::Clipboard, settings.clipboard_hotkey),
            (SHOW_NOTES_HOTKEY, Shortcut::Notes, settings.notes_hotkey),
        ];
        self.hotkeys.unregister_all();
        let mut taken = Vec::new();
        for (id, which, hotkey) in wanted {
            if let Some(hotkey) = hotkey
                && !self.hotkeys.register(id, &hotkey)
            {
                taken.push(which);
            }
        }
        *self.taken.borrow_mut() = taken;
    }

    pub fn shortcut_taken(&self, which: Shortcut) -> bool {
        self.taken.borrow().contains(&which)
    }

    pub fn hotkey(&self, id: u32) {
        let page = if id == SHOW_CLIPBOARD_HOTKEY { Page::Clipboard } else { Page::Notes };
        // A panel that is open but not being typed in is brought into use, not closed.
        if self.ui.get().is_some_and(|ui| ui.window.visible() && ui.window.has_keyboard()) && self.page.get() == page {
            self.hide();
        } else {
            self.show(page);
        }
    }

    pub fn recording(&self) -> Option<Shortcut> {
        self.recording.get()
    }

    pub fn start_recording(&self, which: Shortcut) {
        // Otherwise pressing the current shortcut would trigger it instead.
        self.hotkeys.unregister_all();
        self.recording.set(Some(which));
        self.refresh_settings();
    }

    fn stop_recording(&self) {
        if self.recording.take().is_some() {
            self.register_hotkeys();
            self.refresh_settings();
        }
    }

    fn record_key(&self, which: Shortcut, event: &NSEvent) {
        let flags = event.modifierFlags();
        let code = u32::from(event.keyCode());
        // Escape keeps the old shortcut; Delete removes it.
        let new = match code {
            53 => return self.stop_recording(),
            51 if !flags.intersects(
                NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option,
            ) =>
            {
                None
            }
            _ => {
                let Some(key) = super::hotkeys::key_name(event) else { return };
                let hotkey = Hotkey {
                    control: flags.contains(NSEventModifierFlags::Control),
                    option: flags.contains(NSEventModifierFlags::Option),
                    shift: flags.contains(NSEventModifierFlags::Shift),
                    command: flags.contains(NSEventModifierFlags::Command),
                    code,
                    key,
                };
                if !hotkey.is_usable() {
                    return system::beep();
                }
                Some(hotkey)
            }
        };
        self.recording.set(None);
        self.change_settings(|s| match which {
            Shortcut::Clipboard => s.clipboard_hotkey = new,
            Shortcut::Notes => s.notes_hotkey = new,
        });
        // Also when nothing changed, because recording released them.
        self.register_hotkeys();
        self.refresh_settings();
    }

    // The panel

    fn install_status_item(&self) {
        let Some(button) = self.status.button(mtm()) else { return };
        // SAFETY: the delegate handles this action and outlives the status item.
        unsafe {
            button.setTarget(Some(&self.delegate));
            button.setAction(Some(sel!(blankrStatusClicked:)));
        }
        button.sendActionOn(NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown);
        self.update_status_icon();
    }

    fn update_status_icon(&self) {
        let Some(button) = self.status.button(mtm()) else { return };
        let settings = self.settings();
        let paused = settings.clipboard_enabled && settings.paused;
        button.setImage(menu_bar_icon().as_deref());
        button.setAppearsDisabled(paused);
        let help = match (self.tool_on(Id::KeepAwake), paused) {
            (true, true) => "Blankr. \u{2014} Keep Awake on, clipboard recording paused",
            (true, false) => "Blankr. \u{2014} Keep Awake is on",
            (false, true) => "Blankr. \u{2014} clipboard recording paused",
            (false, false) => "Blankr. quick notes, clipboard and utilities",
        };
        button.setToolTip(Some(&ns(help)));
        button.setAccessibilityLabel(Some(&ns("Blankr.")));
    }

    pub fn status_clicked(&self) {
        let event = NSApplication::sharedApplication(mtm()).currentEvent();
        let secondary = event.is_some_and(|e| {
            e.r#type() == NSEventType::RightMouseDown || e.modifierFlags().contains(NSEventModifierFlags::Control)
        });
        if secondary {
            self.show_status_menu();
            return;
        }
        if self.ui.get().is_some_and(|ui| ui.window.visible()) {
            self.hide();
        } else {
            self.show(self.page.get());
        }
    }

    fn show_status_menu(&self) {
        let Some(button) = self.status.button(mtm()) else { return };
        let settings = self.settings();
        let menu = NSMenu::new(mtm());
        let item = |title: &str, action: Sel| -> Retained<NSMenuItem> {
            // SAFETY: the delegate implements every action used here.
            unsafe {
                let item = menu.addItemWithTitle_action_keyEquivalent(&ns(title), Some(action), &ns(""));
                item.setTarget(Some(&self.delegate));
                item
            }
        };
        item("Open Blankr.", sel!(blankrOpenEditor:));
        item("New Quick Note", sel!(blankrNewNote:));
        if settings.clipboard_enabled {
            let pause = item("Pause Clipboard Recording", sel!(blankrTogglePause:));
            if settings.paused {
                pause.setState(NSControlStateValueOn);
            }
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm()));
        let awake = item("Keep Awake", sel!(blankrToggleKeepAwake:));
        if self.tool_on(Id::KeepAwake) {
            awake.setState(NSControlStateValueOn);
        }
        item("Start Cleaning Mode", sel!(blankrStartCleaning:));
        menu.addItem(&NSMenuItem::separatorItem(mtm()));
        item("Settings\u{2026}", sel!(blankrShowSettings:));
        menu.addItem(&NSMenuItem::separatorItem(mtm()));
        let quit = item("Quit Blankr. Menu Bar", sel!(terminate:));
        // SAFETY: the application handles terminate:.
        unsafe { quit.setTarget(Some(&NSApplication::sharedApplication(mtm()))) };
        let below = NSPoint::new(0.0, button.bounds().size.height + 6.0);
        menu.popUpMenuPositioningItem_atLocation_inView(None, below, Some(&button));
    }

    fn ui(&self) -> &Ui {
        if let Some(ui) = self.ui.get() {
            return ui;
        }
        let ui = self.ui.get_or_init(|| {
            let (notes, history) = (NotesView::new(), HistoryView::new());
            let (other, settings) = (OtherView::new(), SettingsView::new());
            let pages: [&NSView; 4] = [&notes.view, &history.view, &other.view, &settings.view];
            let window = PanelWindow::new(&self.delegate, pages);
            Ui { window, notes, history, other, settings }
        });
        self.apply_transparency();
        ui
    }

    /// Where the status item is on screen.
    fn status_frame(&self) -> objc2_foundation::NSRect {
        self.status.button(mtm()).and_then(|b| b.window()).map_or_else(|| rect(0.0, 0.0, 0.0, 0.0), |w| w.frame())
    }

    pub fn show_named(&self, tab: &str) {
        let page = match tab {
            "notes" => Page::Notes,
            "clipboard" => Page::Clipboard,
            "other" => Page::Other,
            "settings" => Page::Settings,
            _ => self.page.get(),
        };
        self.show(page);
    }

    pub fn show(&self, page: Page) {
        let anchor = self.status_frame();
        let ui = self.ui();
        let was_visible = ui.window.visible();
        self.switch_to(page);
        if !was_visible {
            ui.window.place_below(anchor);
        }
        ui.window.show();
        self.load_page(page, !was_visible);
    }

    fn switch_to(&self, page: Page) {
        let previous = self.page.replace(page);
        if previous != page {
            self.stop_recording();
            if previous == Page::Notes {
                self.flush();
            }
        }
        if let Some(tab) = page.tab() {
            self.change_settings(|s| s.tab = tab);
        }
        self.ui().window.show_page(page);
    }

    /// Fills the page with current data and gives it the keyboard.
    fn load_page(&self, page: Page, reopened: bool) {
        let ui = self.ui();
        match page {
            Page::Notes => ui.notes.reload(&self.notes),
            Page::Clipboard => {
                if reopened {
                    ui.history.reset_search();
                }
                ui.history.refresh(self);
                ui.history.focus();
            }
            Page::Other => ui.other.rebuild(self),
            Page::Settings => ui.settings.rebuild(self),
        }
    }

    pub fn tab_chosen(&self) {
        let page = match self.ui().window.selected_tab() {
            1 => Page::Clipboard,
            2 => Page::Other,
            _ => Page::Notes,
        };
        self.switch_to(page);
        self.load_page(page, false);
    }

    pub fn show_settings(&self) {
        self.show(Page::Settings);
    }

    pub fn toggle_settings(&self) {
        if self.page.get() == Page::Settings {
            self.show(Page::of(self.settings().tab));
        } else {
            self.show(Page::Settings);
        }
    }

    pub fn new_note(&self) {
        self.show(Page::Notes);
        self.ui().notes.create(&self.notes);
    }

    pub fn hide(&self) {
        let Some(ui) = self.ui.get() else { return };
        if !ui.window.visible() {
            return;
        }
        self.stop_recording();
        ui.notes.flush(&self.notes);
        ui.window.hide();
        // A day's backup, taken while nobody is typing.
        let _ = self.notes.back_up_if_due();
        // The list is reloaded next time; no need to keep copies of it in memory.
        ui.history.release();
    }

    /// The panel stays open when you switch to something else; only what you typed is
    /// written out straight away.
    pub fn resigned_key(&self) {
        self.stop_recording();
        self.flush();
    }

    /// Times such as "5 min ago" may be out of date after the panel sat open.
    pub fn became_key(&self) {
        self.refresh_history();
    }

    // Notes

    pub fn with_notes_view(&self, action: impl FnOnce(&NotesView, &Notes)) {
        if let Some(ui) = self.ui.get() {
            action(&ui.notes, &self.notes);
        }
    }

    pub fn with_settings_view(&self, action: impl FnOnce(&SettingsView)) {
        if let Some(ui) = self.ui.get() {
            action(&ui.settings);
        }
    }

    pub fn with_history_view(&self, action: impl FnOnce(&HistoryView)) {
        if let Some(ui) = self.ui.get() {
            action(&ui.history);
        }
    }

    // Keyboard

    /// Feeds a key to the panel as "code,flags,characters", since a test must not take the
    /// keyboard from whoever is using the computer.
    #[cfg(feature = "test-hooks")]
    fn test_key(&self, key: &str) {
        use objc2_foundation::NSString;
        let mut parts = key.splitn(3, ',');
        let code: u16 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let flags: usize = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let typed = NSString::from_str(parts.next().unwrap_or(""));
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::new(0.0, 0.0),
            NSEventModifierFlags(flags),
            0.0,
            0,
            None,
            &typed,
            &typed,
            false,
            code,
        );
        if let (Some(ui), Some(event)) = (self.ui.get(), event) {
            let handled = self.key_pressed(Some(ui.window.window()), &event);
            eprintln!("test key {key}: handled {handled}");
        }
    }

    /// Returns true when the key was a panel command.
    pub fn key_pressed(&self, window: Option<&NSWindow>, event: &NSEvent) -> bool {
        let Some(ui) = self.ui.get() else { return false };
        if !window.is_some_and(|w| ui.window.is(w)) || self.modal.get() {
            return false;
        }
        if let Some(which) = self.recording.get() {
            self.record_key(which, event);
            return true;
        }
        let flags = event.modifierFlags()
            & (NSEventModifierFlags::Command
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option
                | NSEventModifierFlags::Shift);
        let command = flags == NSEventModifierFlags::Command;
        let option = flags == NSEventModifierFlags::Option;
        let code = event.keyCode();
        let typed = event.charactersIgnoringModifiers().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
        let page = self.page.get();

        // Escape
        if code == 53 {
            match page {
                Page::Notes if ui.notes.renaming() => return false,
                Page::Settings => self.toggle_settings(),
                Page::Clipboard if ui.history.has_query() => {
                    ui.history.reset_search();
                    ui.history.refresh(self);
                }
                _ => self.hide(),
            }
            return true;
        }
        if command {
            match typed.as_str() {
                "w" => {
                    self.hide();
                    return true;
                }
                "," => {
                    self.show(Page::Settings);
                    return true;
                }
                "n" => {
                    self.new_note();
                    return true;
                }
                _ => {}
            }
            if let Some(n) = typed.parse::<usize>().ok().filter(|n| (1..=9).contains(n)) {
                match page {
                    Page::Notes => ui.notes.select_nth(&self.notes, n - 1),
                    Page::Clipboard => {
                        if let Some(id) = ui.history.nth(n - 1) {
                            self.choose(id, Choice::Standard);
                        }
                    }
                    Page::Other | Page::Settings => {}
                }
                return true;
            }
        }
        if page != Page::Clipboard {
            return false;
        }
        match code {
            125 => ui.history.move_selection(1),
            126 => ui.history.move_selection(-1),
            36 | 76 => {
                if let Some((id, _)) = ui.history.selected() {
                    let choice = if flags == NSEventModifierFlags::Option | NSEventModifierFlags::Shift {
                        Choice::PastePlain
                    } else if option {
                        Choice::Paste
                    } else {
                        Choice::Standard
                    };
                    self.choose(id, choice);
                }
            }
            51 if command || option => {
                if let Some((id, _)) = ui.history.selected() {
                    self.delete_item(id);
                }
            }
            35 if option => {
                if let Some((id, pinned)) = ui.history.selected() {
                    self.toggle_pin(id, pinned);
                }
            }
            _ => {
                let letter = typed.chars().next().filter(|_| command);
                let Some(id) = letter.and_then(|l| ui.history.pinned(l)) else { return false };
                self.choose(id, Choice::Standard);
            }
        }
        true
    }
}
