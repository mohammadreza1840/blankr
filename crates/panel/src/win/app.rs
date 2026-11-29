//! The helper's state and what ties its parts together.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;

use blankr_core::VERSION;
use blankr_core::theme::{Appearance, Look};
use blankr_core::tools::{Id, Note, Tool};
use blankr_store::privacy::TextRules;
use blankr_store::{Clipboard, Hotkey, Notes, Settings, Tab, now};
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use blankr_ui::win::windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::*;
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::{
    Debounce, MenuItem, Modifiers, Prefs, WindowSpec, after, alert, beep, create_window, data_directory, every,
    focused, is_appearance_change, modifiers, observe, popup_menu, quit_loop, show, use_look,
};
use blankr_ui::{keys, messages, product, save_look, saved_look};

use super::clipboard::Monitor;
use super::dismiss;
use super::history::HistoryView;
use super::hotkeys::{self, Problem};
use super::monitor::MonitorView;
use super::notes::NotesView;
use super::other::OtherView;
use super::settings::SettingsView;
use super::system;
use super::tools;
use super::tray;
use super::window::PanelWindow;

const HOUSEKEEPING_SECONDS: f64 = 3600.0;
/// Programs often set several formats one after another.
const SETTLE_SECONDS: f64 = 0.1;
const SHOW_CLIPBOARD_HOTKEY: i32 = 1;
const SHOW_NOTES_HOTKEY: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Notes,
    Clipboard,
    System,
    Other,
    Settings,
}

const PAGES: [Page; 5] = [Page::Notes, Page::Clipboard, Page::System, Page::Other, Page::Settings];

impl Page {
    fn of(tab: Tab) -> Page {
        match tab {
            Tab::Notes => Page::Notes,
            Tab::Clipboard => Page::Clipboard,
            Tab::System => Page::System,
            Tab::Other => Page::Other,
        }
    }

    /// The tab to remember; settings are not one.
    fn tab(self) -> Option<Tab> {
        match self {
            Page::Notes => Some(Tab::Notes),
            Page::Clipboard => Some(Tab::Clipboard),
            Page::System => Some(Tab::System),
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
    pub system: MonitorView,
    pub other: OtherView,
    pub settings: SettingsView,
}

impl Ui {
    fn page(&self, page: Page) -> HWND {
        match page {
            Page::Notes => self.notes.view.hwnd,
            Page::Clipboard => self.history.view.hwnd,
            Page::System => self.system.page.view.hwnd,
            Page::Other => self.other.page.view.hwnd,
            Page::Settings => self.settings.page.view.hwnd,
        }
    }

    fn layout(&self) {
        self.window.layout();
        let scale = self.window.scale();
        let (x, y, width, height) = self.window.page_area();
        for page in PAGES {
            blankr_ui::win::move_window(self.page(page), x, y, width, height);
        }
        self.notes.layout(scale);
        self.history.layout(scale);
        self.system.layout(scale);
        self.other.page.layout();
        self.settings.page.layout();
    }
}

pub struct App {
    prefs: Prefs,
    /// A hidden window that receives the tray icon's, shortcuts' and system's messages.
    hub: HWND,
    pub notes: Notes,
    pub history: RefCell<Clipboard>,
    settings: RefCell<Settings>,
    rules: RefCell<TextRules>,
    ui: OnceCell<Ui>,
    page: Cell<Page>,
    monitor: Monitor,
    listening: Cell<bool>,
    settle: Debounce,
    /// Where each program that was copied from lives, for its icon and name.
    programs: RefCell<BTreeMap<String, String>>,
    /// Shortcuts that couldn't be registered.
    problems: RefCell<Vec<(Shortcut, Problem)>>,
    recording: Cell<Option<Shortcut>>,
    ignore_next: Cell<bool>,
    /// A file chooser is open, so the panel's keyboard commands are off.
    modal: Cell<bool>,
    tools: Vec<Box<dyn Tool>>,
    /// Why a utility could not be switched on, until it is tried again.
    tool_notes: RefCell<Vec<(Id, Note)>>,
}

fn report(what: &str, error: &blankr_store::Error) {
    alert(None, what, &format!("{error}\nNothing was changed or deleted."));
}

/// What the item that ends the program is called.
pub fn quit_title() -> String {
    let product = product();
    if product.has_editor { format!("Quit {} Tray", product.name) } else { format!("Quit {}", product.name) }
}

fn programs_file() -> PathBuf {
    data_directory().join("Panel").join("programs.json")
}

fn create_hub() -> HWND {
    let title = format!("{} tray", product().name);
    create_window(
        WindowSpec {
            class: "Blankr.Hub",
            title: &title,
            // Never shown. A message-only window would miss the system's broadcasts.
            style: WS_OVERLAPPED,
            ex_style: WS_EX_TOOLWINDOW,
            frame: RECT::default(),
            parent: None,
        },
        Box::new(|_, message, wparam, lparam| super::with(|app| app.hub_message(message, wparam, lparam)).flatten()),
    )
}

impl App {
    /// Opens the helper's data. `None` if it can't be.
    pub fn launch() -> Option<App> {
        let directory = data_directory().join("Panel");
        let notes = match Notes::open(&directory) {
            Ok(notes) => notes,
            Err(e) => {
                report(&format!("{} couldn't open your quick notes.", product().name), &e);
                return None;
            }
        };
        let history = match Clipboard::open(&directory) {
            Ok(history) => history,
            Err(e) => {
                report(&format!("{} couldn't open the clipboard history.", product().name), &e);
                return None;
            }
        };
        let settings =
            notes.saved_settings().ok().flatten().unwrap_or_else(|| Settings::first(product().shifted_shortcuts));
        let page = Page::of(settings.tab);
        let programs =
            std::fs::read(programs_file()).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
        Some(App {
            prefs: Prefs::shared(),
            hub: create_hub(),
            notes,
            history: RefCell::new(history),
            rules: RefCell::new(TextRules::new(&settings)),
            settings: RefCell::new(settings),
            ui: OnceCell::new(),
            page: Cell::new(page),
            monitor: Monitor::default(),
            listening: Cell::new(false),
            settle: Debounce::default(),
            programs: RefCell::new(programs),
            problems: RefCell::default(),
            recording: Cell::new(None),
            ignore_next: Cell::new(false),
            modal: Cell::new(false),
            tools: tools::all(),
            tool_notes: RefCell::default(),
        })
    }

    pub fn start(&self, show: Option<String>) {
        self.prefs.set_string(keys::PANEL_VERSION, VERSION);
        use_look(self.look());
        tray::add(self.hub, self.tray_tip(), 10);
        system::follow_foreground();
        // SAFETY: asking to hear when the screen locks, for this window.
        unsafe {
            let _ = WTSRegisterSessionNotification(self.hub, NOTIFY_FOR_THIS_SESSION);
        }
        self.register_hotkeys();
        self.update_listening();
        self.housekeeping();
        every(HOUSEKEEPING_SECONDS, || {
            super::with(App::housekeeping);
        });
        observe(messages::SHOW_PANEL, |tab| {
            super::with(|app| app.show_named(&tab));
        });
        observe(messages::LOOK_FROM_EDITOR, |message| {
            super::with(|app| {
                if let Some(look) = Look::parse(&message) {
                    app.show_look(look);
                    app.reload_colors();
                }
            });
        });
        observe(messages::QUIT_PANEL, |reason| {
            super::with(|app| {
                if reason == "disabled" {
                    let _ = system::set_open_at_login(false);
                }
                app.quit();
            });
        });
        #[cfg(feature = "test-hooks")]
        {
            // "key,modifiers": a virtual key code and 1 Ctrl, 2 Shift, 4 Alt.
            observe("testKey", |value| {
                let mut parts = value.splitn(2, ',').map(|p| p.parse::<u32>().unwrap_or(0));
                let (key, held) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
                let held = Modifiers { control: held & 1 != 0, shift: held & 2 != 0, alt: held & 4 != 0, win: false };
                super::with(|app| app.key_pressed(key, held));
            });
            observe("testTool", |value| {
                super::with(|app| match value.as_str() {
                    "awake" => app.set_tool(Id::KeepAwake, !app.tool_on(Id::KeepAwake)),
                    "cleaning" => app.set_tool(Id::Cleaning, !app.tool_on(Id::Cleaning)),
                    "record" => app.change_settings(|s| s.clipboard_enabled = !s.clipboard_enabled),
                    _ => {}
                });
            });
            observe("testExitKeys", |held| tools::cleaning::test_exit_keys(held == "1"));
            observe("testGlass", |value| {
                super::with(|app| {
                    app.choose_transparency(value.parse().unwrap_or(0));
                    app.refresh_settings();
                });
            });
            observe("testTheme", |value| {
                super::with(|app| app.choose_appearance(Appearance::from_key(&value)));
            });
        }
        if let Some(tab) = show {
            // After the message loop has started, so the panel can take the keyboard.
            after(0.1, move || {
                super::with(|app| app.show_named(&tab));
            });
        }
    }

    // System messages

    fn hub_message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        const WTS_SESSION_LOCK: usize = 7;
        const WTS_SESSION_UNLOCK: usize = 8;
        // Signing out of the session, or switching to another user.
        const WTS_CONSOLE_DISCONNECT: usize = 2;
        const WTS_REMOTE_DISCONNECT: usize = 4;
        match message {
            tray::MESSAGE => {
                match (lparam.0 & 0xFFFF) as u32 {
                    tray::SELECT | tray::KEY_SELECT => self.tray_clicked(),
                    WM_CONTEXTMENU => {
                        let at = tray::event_point(wparam.0);
                        after(0.0, move || {
                            super::with(|app| app.tray_menu(at));
                        });
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                self.hotkey(wparam.0 as i32);
                Some(LRESULT(0))
            }
            WM_CLIPBOARDUPDATE => {
                self.settle.schedule(SETTLE_SECONDS, || {
                    super::with(App::copied);
                });
                Some(LRESULT(0))
            }
            WM_WTSSESSION_CHANGE => {
                if matches!(wparam.0, WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT) {
                    tools::cleaning::finish();
                    tools::keep_awake::session_locked(true);
                    // Nobody is looking.
                    if let Some(ui) = self.ui.get() {
                        ui.system.stop();
                    }
                } else if wparam.0 == WTS_SESSION_UNLOCK {
                    tools::keep_awake::session_locked(false);
                    if self.page.get() == Page::System
                        && let Some(ui) = self.ui.get()
                        && ui.window.visible()
                    {
                        ui.system.start();
                    }
                }
                Some(LRESULT(0))
            }
            // A mouse button, heard of only while the panel is open.
            WM_INPUT => {
                if !self.modal.get() && dismiss::clicked_elsewhere_in_tray(lparam, tray::position(self.hub)) {
                    after(0.0, || {
                        super::with(App::hide);
                    });
                }
                // Windows tidies up after this message.
                None
            }
            WM_POWERBROADCAST => {
                if wparam.0 == PBT_APMSUSPEND as usize {
                    tools::cleaning::finish();
                    self.flush();
                }
                Some(LRESULT(1))
            }
            WM_DISPLAYCHANGE => {
                after(0.0, || {
                    tools::cleaning::screens_changed();
                    super::with(App::rescaled);
                });
                None
            }
            // Asked to close, as by an installer.
            WM_CLOSE => {
                self.quit();
                Some(LRESULT(0))
            }
            WM_QUERYENDSESSION => {
                tools::cleaning::finish();
                self.flush();
                Some(LRESULT(1))
            }
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    self.will_quit();
                }
                Some(LRESULT(0))
            }
            _ if is_appearance_change(message, wparam, lparam) => {
                after(0.0, || {
                    super::with(App::apply_appearance);
                });
                None
            }
            other if other == tray::taskbar_created() => {
                tray::add(self.hub, self.tray_tip(), 3);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    /// The chosen theme and glass, shared with the editor.
    pub fn look(&self) -> Look {
        saved_look(&self.prefs)
    }

    /// Saves a choice and shows it at once, here and in the editor.
    fn change_look(&self, look: Look) {
        save_look(&self.prefs, look);
        self.show_look(look);
        if product().has_editor {
            blankr_ui::win::post("editor", messages::LOOK_FROM_PANEL, &look.message());
        }
    }

    /// Changes only the glass, while the slider moves: the settings page stays put.
    pub fn choose_transparency(&self, percent: u8) {
        self.change_look(Look { transparency: percent.min(100), ..self.look() });
    }

    pub fn choose_appearance(&self, appearance: Appearance) {
        self.change_look(Look { appearance, ..self.look() });
        self.reload_colors();
    }

    /// Puts a theme and glass setting on the panel.
    fn show_look(&self, look: Look) {
        let theme_changed = use_look(look);
        let Some(ui) = self.ui.get() else { return };
        ui.window.theme_changed();
        if theme_changed {
            ui.notes.apply_colors();
            ui.history.apply_colors();
        }
    }

    /// Rebuilds the page in view, for new colors and so that settings can say what
    /// Windows allows.
    fn reload_colors(&self) {
        if self.ui.get().is_some_and(|ui| ui.window.visible()) {
            self.load_page(self.page.get(), false);
        }
    }

    /// Follows the system's light or dark choice and its transparency setting.
    fn apply_appearance(&self) {
        self.show_look(self.look());
        self.reload_colors();
    }

    fn housekeeping(&self) {
        let settings = self.settings();
        if let Err(e) = self.history.borrow().trim(&settings, now()) {
            eprintln!("{}: trimming history failed: {e}", product().name);
        }
        if let Err(e) = self.notes.back_up_if_due() {
            eprintln!("{}: backing up notes failed: {e}", product().name);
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
            eprintln!("{}: clearing history failed: {e}", product().name);
        }
        tray::remove(self.hub);
    }

    pub fn quit(&self) {
        quit_loop();
    }

    /// Stops running in the tray altogether, until the editor switches it on again.
    pub fn disable_background(&self) {
        self.flush();
        self.prefs.set_bool(keys::RUN_IN_BACKGROUND, false);
        let _ = system::set_open_at_login(false);
        blankr_ui::win::post("editor", messages::BACKGROUND_CHANGED, "");
        self.quit();
    }

    fn open_editor(&self) {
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
            eprintln!("{}: saving settings failed: {e}", product().name);
        }
        *self.rules.borrow_mut() = TextRules::new(&after_change);
        *self.settings.borrow_mut() = after_change.clone();
        if (&before.clipboard_hotkey, &before.notes_hotkey)
            != (&after_change.clipboard_hotkey, &after_change.notes_hotkey)
        {
            self.register_hotkeys();
        }
        if (before.clipboard_enabled, before.paused) != (after_change.clipboard_enabled, after_change.paused) {
            self.update_listening();
        }
        if (before.max_items, before.keep_days) != (after_change.max_items, after_change.keep_days) {
            let _ = self.history.borrow().trim(&after_change, now());
        }
        tray::update(self.hub, &self.tray_tip());
        self.refresh_history();
    }

    fn toggle_pause(&self) {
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
            ui.settings.rebuild(self, ui.window.scale());
        }
    }

    pub fn set_modal(&self, modal: bool) {
        self.modal.set(modal);
        if !modal && let Some(ui) = self.ui.get() {
            ui.window.take_keyboard();
        }
    }

    /// The panel's window, once it exists.
    pub fn panel(&self) -> Option<HWND> {
        self.ui.get().map(|ui| ui.window.hwnd)
    }

    // Programs

    pub fn program_path(&self, id: &str) -> Option<String> {
        self.programs.borrow().get(id).cloned()
    }

    pub fn remember_program(&self, id: &str, path: &str) {
        if self.program_path(id).as_deref() == Some(path) {
            return;
        }
        self.programs.borrow_mut().insert(id.to_owned(), path.to_owned());
        let saved = serde_json::to_vec(&*self.programs.borrow())
            .map_err(std::io::Error::other)
            .and_then(|data| std::fs::write(programs_file(), data));
        if let Err(e) = saved {
            eprintln!("{}: saving the program list failed: {e}", product().name);
        }
    }

    // Clipboard

    fn update_listening(&self) {
        let settings = self.settings();
        let wanted = settings.clipboard_enabled && !settings.paused;
        if wanted == self.listening.get() {
            return;
        }
        // SAFETY: listening for the hidden window of this thread.
        unsafe {
            if wanted {
                // Whatever is on the clipboard already was copied before recording began.
                self.monitor.skip_current();
                self.listening.set(AddClipboardFormatListener(self.hub).is_ok());
            } else {
                let _ = RemoveClipboardFormatListener(self.hub);
                self.listening.set(false);
                self.settle.cancel();
            }
        }
    }

    fn copied(&self) {
        if !self.listening.get() || !self.monitor.changed() {
            return;
        }
        if self.ignore_next.replace(false) {
            self.refresh_settings();
            return;
        }
        let settings = self.settings();
        let Some(copy) = self.monitor.read(self.hub, &settings) else { return };
        if self.rules.borrow().check(&copy.clip.text).is_some() {
            return;
        }
        if let (Some(id), Some(path)) = (&copy.clip.app_id, &copy.program) {
            self.remember_program(id, path);
        }
        let added = {
            let mut history = self.history.borrow_mut();
            let added = history.add(&copy.clip, now());
            if matches!(added, Ok(Some(_))) {
                let _ = history.trim(&settings, now());
            }
            added
        };
        match added {
            Ok(Some(_)) => self.show_new_copy(),
            Ok(None) => {}
            Err(e) => eprintln!("{}: recording a copy failed: {e}", product().name),
        }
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
        if !self.monitor.write(self.hub, &contents, choice == Choice::PastePlain) {
            // Another program is holding the clipboard.
            return beep();
        }
        let _ = self.history.borrow().touch(id, now());
        self.refresh_history();
        let paste = match choice {
            Choice::Standard => self.settings().paste_automatically,
            Choice::Copy => false,
            Choice::Paste | Choice::PastePlain => true,
        };
        let target = paste.then(system::paste_target).flatten();
        if let Some(ui) = self.ui.get() {
            ui.history.say(if target.is_some() { "Pasted" } else { "Copied" });
        }
        if let Some(target) = target {
            // The panel stays open; the program you were in takes the keyboard back.
            system::bring_forward(target);
            after(0.15, system::paste);
        }
    }

    pub fn delete_item(&self, id: i64) {
        if let Err(e) = self.history.borrow().delete(id) {
            eprintln!("{}: deleting failed: {e}", product().name);
        }
        self.refresh_history();
    }

    pub fn toggle_pin(&self, id: i64, pinned: bool) {
        if let Ok(false) = self.history.borrow().set_pinned(id, !pinned) {
            // Every shortcut letter is in use.
            beep();
        }
        self.refresh_history();
    }

    pub fn clear_history(&self, everything: bool) {
        if let Err(e) = self.history.borrow().clear(everything) {
            eprintln!("{}: clearing history failed: {e}", product().name);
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
        tray::update(self.hub, &self.tray_tip());
        if self.page.get() == Page::Other
            && let Some(ui) = self.ui.get()
        {
            ui.other.rebuild(self, ui.window.scale());
        }
    }

    // Shortcuts

    fn unregister_hotkeys(&self) {
        hotkeys::unregister(self.hub, SHOW_CLIPBOARD_HOTKEY);
        hotkeys::unregister(self.hub, SHOW_NOTES_HOTKEY);
    }

    fn register_hotkeys(&self) {
        let settings = self.settings();
        let wanted: [(i32, Shortcut, Option<Hotkey>); 2] = [
            (SHOW_CLIPBOARD_HOTKEY, Shortcut::Clipboard, settings.clipboard_hotkey),
            (SHOW_NOTES_HOTKEY, Shortcut::Notes, settings.notes_hotkey),
        ];
        self.unregister_hotkeys();
        let mut problems = Vec::new();
        for (id, which, hotkey) in wanted {
            if let Some(hotkey) = hotkey
                && let Err(problem) = hotkeys::register(self.hub, id, &hotkey)
            {
                problems.push((which, problem));
            }
        }
        *self.problems.borrow_mut() = problems;
    }

    pub fn shortcut_problem(&self, which: Shortcut) -> Option<Problem> {
        self.problems.borrow().iter().find(|(s, _)| *s == which).map(|(_, p)| *p)
    }

    fn hotkey(&self, id: i32) {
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
        self.unregister_hotkeys();
        self.recording.set(Some(which));
        self.refresh_settings();
        if let Some(ui) = self.ui.get() {
            blankr_ui::win::focus(ui.window.hwnd);
        }
    }

    fn stop_recording(&self) {
        if self.recording.take().is_some() {
            self.register_hotkeys();
            self.refresh_settings();
        }
    }

    fn record_key(&self, which: Shortcut, key: u32, held: Modifiers) {
        // Escape keeps the old shortcut; Delete removes it.
        let new = if key == u32::from(VK_ESCAPE.0) {
            return self.stop_recording();
        } else if key == u32::from(VK_DELETE.0) && !(held.control || held.alt || held.win) {
            None
        } else {
            let Some(hotkey) = hotkeys::recorded(key, held) else { return };
            if !hotkey.is_usable() {
                return beep();
            }
            Some(hotkey)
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

    // The tray

    fn tray_tip(&self) -> String {
        let settings = self.settings();
        let paused = settings.clipboard_enabled && settings.paused;
        let name = product().name;
        match (self.tool_on(Id::KeepAwake), paused) {
            (true, true) => format!("{name} \u{2014} Keep Awake on, clipboard recording paused"),
            (true, false) => format!("{name} \u{2014} Keep Awake is on"),
            (false, true) => format!("{name} \u{2014} clipboard recording paused"),
            (false, false) => format!("{name} \u{2014} quick notes, clipboard and utilities"),
        }
    }

    fn tray_clicked(&self) {
        if self.ui.get().is_some_and(|ui| ui.window.visible()) {
            self.hide();
        } else {
            self.show(self.page.get());
        }
    }

    fn tray_menu(&self, at: POINT) {
        let settings = self.settings();
        let check = |id, title, checked| MenuItem::Command { id, title, checked, enabled: true };
        let (open, quit) = (format!("Open {}", product().name), quit_title());
        let mut items = Vec::new();
        if product().has_editor {
            items.push(MenuItem::new(1, &open));
        }
        items.push(MenuItem::new(2, "New Quick Note"));
        if settings.clipboard_enabled {
            items.push(check(3, "Pause Clipboard Recording", settings.paused));
        }
        items.extend([
            MenuItem::Separator,
            check(4, "Keep Awake", self.tool_on(Id::KeepAwake)),
            MenuItem::new(5, "Start Cleaning Mode"),
            MenuItem::Separator,
            MenuItem::new(6, "Settings\u{2026}"),
            MenuItem::Separator,
            MenuItem::new(7, &quit),
        ]);
        match popup_menu(self.hub, at, &items) {
            Some(1) => self.open_editor(),
            Some(2) => self.new_note(),
            Some(3) => self.toggle_pause(),
            Some(4) => self.set_tool(Id::KeepAwake, !self.tool_on(Id::KeepAwake)),
            // After the menu has closed.
            Some(5) => {
                after(0.2, || {
                    super::with(|app| {
                        app.set_tool(Id::Cleaning, true);
                        // A reason it couldn't start is shown on the Other tab.
                        if app.tool_note(Id::Cleaning).is_some() {
                            app.show_named("other");
                        }
                    });
                });
            }
            Some(6) => self.show(Page::Settings),
            Some(7) => self.quit(),
            _ => {}
        }
    }

    // The panel

    fn ui(&self) -> &Ui {
        if let Some(ui) = self.ui.get() {
            return ui;
        }
        let ui = self.ui.get_or_init(|| {
            let window = PanelWindow::new();
            let parent = window.hwnd;
            let ui = Ui {
                notes: NotesView::new(parent),
                history: HistoryView::new(parent),
                system: MonitorView::new(parent),
                other: OtherView::new(parent),
                settings: SettingsView::new(parent),
                window,
            };
            for page in PAGES {
                show(ui.page(page), false);
            }
            ui
        });
        ui.window.theme_changed();
        ui
    }

    pub fn show_named(&self, tab: &str) {
        let page = match tab {
            "notes" => Page::Notes,
            "clipboard" => Page::Clipboard,
            "system" => Page::System,
            "other" => Page::Other,
            "settings" => Page::Settings,
            _ => self.page.get(),
        };
        self.show(page);
    }

    pub fn show(&self, page: Page) {
        let ui = self.ui();
        let was_visible = ui.window.visible();
        self.switch_to(page);
        if !was_visible {
            ui.window.place_near(tray::position(self.hub));
            ui.layout();
        }
        ui.window.show();
        dismiss::watch(self.hub, true);
        self.load_page(page, !was_visible);
    }

    /// The screens or their scaling changed: put an open panel back in place.
    pub fn rescaled(&self) {
        if let Some(ui) = self.ui.get()
            && ui.window.visible()
        {
            ui.window.place_near(tray::position(self.hub));
            ui.layout();
            self.load_page(self.page.get(), false);
        }
    }

    fn switch_to(&self, page: Page) {
        let previous = self.page.replace(page);
        if previous != page {
            self.stop_recording();
            if previous == Page::Notes {
                self.flush();
            }
            if previous == Page::System
                && let Some(ui) = self.ui.get()
            {
                ui.system.stop();
            }
        }
        if let Some(tab) = page.tab() {
            self.change_settings(|s| s.tab = tab);
        }
        let ui = self.ui();
        ui.window.show_page(page);
        for other in PAGES {
            show(ui.page(other), other == page);
        }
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
            Page::System => ui.system.start(),
            Page::Other => ui.other.rebuild(self, ui.window.scale()),
            Page::Settings => ui.settings.rebuild(self, ui.window.scale()),
        }
    }

    /// A reading for the System tab, if it is still in view.
    pub fn read_system(&self) {
        if self.page.get() == Page::System
            && let Some(ui) = self.ui.get()
            && ui.window.visible()
        {
            ui.system.read_if_running();
        }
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
        dismiss::watch(self.hub, false);
        ui.system.stop();
        // A day's backup, taken while nobody is typing.
        let _ = self.notes.back_up_if_due();
        // The list is reloaded next time; no need to keep copies of it in memory.
        ui.history.release();
    }

    /// The panel stays open when you switch to something else (only another icon by the
    /// clock closes it); what you typed is written out straight away.
    pub fn resigned_key(&self) {
        self.stop_recording();
        self.flush();
    }

    /// Times such as "5 min ago" may be out of date after the panel sat open.
    pub fn became_key(&self) {
        if self.ui.get().is_some_and(|ui| ui.window.has_keyboard()) {
            self.refresh_history();
        }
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

    /// Sees each message before it is delivered; true means it has been dealt with.
    pub fn translate(&self, message: &MSG) -> bool {
        if !matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
            return false;
        }
        let Some(ui) = self.ui.get() else { return false };
        let panel = ui.window.hwnd;
        // SAFETY: a query.
        let ours = message.hwnd == panel || unsafe { IsChild(panel, message.hwnd).as_bool() };
        if !ours || self.modal.get() {
            return false;
        }
        let key = message.wParam.0 as u32;
        let held = modifiers();
        // Tab moves between controls, except where it types a tab.
        if key == u32::from(VK_TAB.0) && !held.control && !held.alt && self.recording.get().is_none() {
            if self.page.get() == Page::Notes && ui.notes.is_text(focused()) {
                return false;
            }
            // SAFETY: the panel and the current message.
            return unsafe { IsDialogMessageW(panel, message).as_bool() };
        }
        self.key_pressed(key, held)
    }

    /// Returns true when the key was a panel command.
    fn key_pressed(&self, key: u32, held: Modifiers) -> bool {
        let Some(ui) = self.ui.get() else { return false };
        if let Some(which) = self.recording.get() {
            self.record_key(which, key, held);
            return true;
        }
        let command = held.control && !held.alt && !held.shift && !held.win;
        let option = held.alt && !held.control && !held.win;
        let virtual_key = VIRTUAL_KEY(key as u16);
        let page = self.page.get();

        if virtual_key == VK_ESCAPE {
            match page {
                // The rename field cancels itself.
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
            match virtual_key {
                VK_W => {
                    self.hide();
                    return true;
                }
                VK_OEM_COMMA => {
                    self.show(Page::Settings);
                    return true;
                }
                VK_N => {
                    self.new_note();
                    return true;
                }
                _ => {}
            }
            let number = match key {
                0x31..=0x39 => Some(key as usize - 0x31),
                0x61..=0x69 => Some(key as usize - 0x61),
                _ => None,
            };
            if let Some(n) = number {
                match page {
                    Page::Notes => ui.notes.select_nth(&self.notes, n),
                    Page::Clipboard => {
                        if let Some(id) = ui.history.nth(n) {
                            self.choose(id, Choice::Standard);
                        }
                    }
                    Page::System | Page::Other | Page::Settings => {}
                }
                return true;
            }
        }
        if page == Page::Notes {
            return virtual_key == VK_RETURN
                && !(held.control || held.alt || held.shift)
                && ui.notes.is_text(focused())
                && ui.notes.insert_newline();
        }
        if page != Page::Clipboard {
            return false;
        }
        match virtual_key {
            VK_DOWN => ui.history.move_selection(1),
            VK_UP => ui.history.move_selection(-1),
            // On a button, Enter is left to the button.
            VK_RETURN if ui.history.owns(focused()) || cfg!(feature = "test-hooks") => {
                if let Some((id, _)) = ui.history.selected() {
                    let choice = if option && held.shift {
                        Choice::PastePlain
                    } else if option {
                        Choice::Paste
                    } else {
                        Choice::Standard
                    };
                    self.choose(id, choice);
                }
            }
            VK_DELETE | VK_BACK if option || (command && virtual_key == VK_DELETE) => {
                if let Some((id, _)) = ui.history.selected() {
                    self.delete_item(id);
                }
            }
            VK_P if option => {
                if let Some((id, pinned)) = ui.history.selected() {
                    self.toggle_pin(id, pinned);
                }
            }
            _ => {
                let letter = u8::try_from(key)
                    .ok()
                    .filter(|k| command && k.is_ascii_uppercase())
                    .map(|k| char::from(k.to_ascii_lowercase()));
                let Some(id) = letter.and_then(|l| ui.history.pinned(l)) else { return false };
                self.choose(id, Choice::Standard);
            }
        }
        true
    }
}
