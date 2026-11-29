//! The settings page of the panel.

use std::cell::{Cell, RefCell};

use blankr_core::theme::{ACCENT, Appearance, DANGER, EDITOR_BG, IDLE_TAB, Rgba, SECONDARY_TEXT, SEPARATOR, TEXT, rgb};
use blankr_store::{Sort, privacy};
use blankr_ui::product;
use blankr_ui::win::windows::Win32::Foundation::HWND;
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::windows::core::w;
use blankr_ui::win::{
    Align, Button, Font, GlassSupport, after, choose_files, companion_running, create_control, glass_support, ink,
    set_colors, style_scrollbars, themed, tooltip, window_text,
};

use super::app::{App, Shortcut, quit_title};
use super::hotkeys::Problem;
use super::page::{
    Column, Dropdown, Label, ScrollPage, Style, Tick, backdrop, paint_label, plain, set_font, set_text, symbol_button,
};
use super::system::{self, LoginState};

const LEFT: f64 = 18.0;
const ORANGE: Rgba = rgb(0xE8871E);

#[derive(Debug, Clone, PartialEq)]
enum Command {
    Login(bool),
    Tray(bool),
    Record(bool),
    Pause(bool),
    Paste(bool),
    Sensitive(bool),
    ClearOnQuit(bool),
    IgnoreNext,
    Size(u32),
    Keep(u32),
    Order(Sort),
    AddApp,
    RemoveApp(String),
    Clear,
    ClearAll,
    Quit,
    StartupSettings,
    Shortcut(Shortcut),
    Theme(Appearance),
}

const SIZES: &[(u32, &str)] =
    &[(50, "50 items"), (100, "100 items"), (200, "200 items"), (500, "500 items"), (1000, "1,000 items")];
const AGES: &[(u32, &str)] = &[(0, "Until pushed out"), (1, "1 day"), (7, "7 days"), (30, "30 days"), (90, "90 days")];
const ORDERS: &[(Sort, &str)] =
    &[(Sort::LastCopied, "Last copied"), (Sort::FirstCopied, "First copied"), (Sort::MostCopied, "Most copied")];

/// Runs a command once the control that sent it is free to be rebuilt.
fn send(command: Command) {
    after(0.0, move || {
        super::with(|app| app.with_settings_view(|view| view.apply(app, command)));
    });
}

fn heading(c: &mut Column, title: &str) {
    c.y += 14.0;
    let style = Style::new(11.0, themed(SECONDARY_TEXT), plain()).semibold();
    c.text_at(title, LEFT, c.y, c.width() - 2.0 * LEFT, style);
    c.y += 22.0;
}

fn note(c: &mut Column, content: &str, color: Rgba) {
    let (_, height) = c.text_at(content, LEFT, c.y, c.width() - 2.0 * LEFT, Style::new(11.5, color, plain()));
    c.y += height + 8.0;
}

fn checkbox(c: &mut Column, title: &str, on: bool, command: fn(bool) -> Command) {
    let width = c.width() - 2.0 * LEFT;
    let tick = Tick { title, on, size: 12.5, wash: plain };
    c.checkbox(tick, LEFT, width, move |on| send(command(on)));
    c.y += 28.0;
}

fn buttons(c: &mut Column, list: Vec<(&str, Command)>) {
    let mut x = LEFT;
    for (title, command) in list {
        x += c.button(title, x, plain, move || send(command.clone())) + 8.0;
    }
    c.y += 32.0;
}

fn row_title(c: &mut Column, title: &str) {
    c.text_at(title, LEFT, c.y + 4.0, 150.0, Style::new(12.5, themed(TEXT), plain()));
}

fn dropdown<T: Copy + PartialEq + 'static>(
    c: &mut Column,
    title: &str,
    choices: &'static [(T, &'static str)],
    current: T,
    command: fn(T) -> Command,
) {
    row_title(c, title);
    let names = choices.iter().map(|(_, name)| (*name).to_owned()).collect();
    let selected = choices.iter().position(|(v, _)| *v == current).unwrap_or(0);
    let width = c.width() - 2.0 * LEFT - 160.0;
    let menu = Dropdown { name: title, choices: names, selected, wash: plain };
    c.dropdown(menu, LEFT + 160.0, width, move |index| {
        if let Some((value, _)) = choices.get(index) {
            send(command(*value));
        }
    });
    c.y += 32.0;
}

fn shortcut(c: &mut Column, app: &App, which: Shortcut, title: &str) {
    row_title(c, title);
    let settings = app.settings();
    let current = match which {
        Shortcut::Clipboard => settings.clipboard_hotkey,
        Shortcut::Notes => settings.notes_hotkey,
    };
    let recording = app.recording() == Some(which);
    let shown = match (&current, recording) {
        (_, true) => "Type shortcut\u{2026}".to_owned(),
        (Some(hotkey), _) => hotkey.display(),
        (None, _) => "None".to_owned(),
    };
    let scale = c.scale;
    let name = format!("Change the {title} shortcut: {shown}");
    let button = Button::new(c.view.hwnd, &name, move |canvas, state| {
        let color = themed(if recording { ACCENT } else { TEXT });
        let label = Label { text: &shown, font: Font::semibold(12.5 * scale), color, prominent: true, scale };
        paint_label(canvas, state, plain(), label);
    })
    .on_click(move || send(Command::Shortcut(which)));
    let width = c.width() - 2.0 * LEFT - 160.0;
    c.place(button.hwnd, LEFT + 160.0, c.y, width, 24.0);
    c.y += 30.0;
    match app.shortcut_problem(which) {
        Some(Problem::Taken) => {
            note(c, "Another app is using this shortcut. Choose a different one.", themed(DANGER));
        }
        Some(Problem::Types) => note(
            c,
            "Your keyboard layout uses these keys to type a character. Choose a different shortcut.",
            themed(DANGER),
        ),
        None => {}
    }
}

/// System, Light or Dark, side by side with the chosen one filled in.
fn theme_choice(c: &mut Column, current: Appearance) {
    const GAP: f64 = 3.0;
    row_title(c, "Theme");
    let scale = c.scale;
    let (left, total) = (LEFT + 152.0, c.width() - 2.0 * LEFT - 152.0);
    let each = (total - 2.0 * GAP) / Appearance::ALL.len() as f64;
    for (index, appearance) in Appearance::ALL.into_iter().enumerate() {
        let chosen = appearance == current;
        let title = appearance.title();
        let name = format!("Theme: {title}{}", if chosen { ", selected" } else { "" });
        let button = Button::new(c.view.hwnd, &name, move |canvas, state| {
            backdrop(canvas, plain());
            let radius = 5.0 * scale;
            if chosen {
                canvas.round(canvas.bounds(), radius, themed(ACCENT));
            } else {
                canvas.round(canvas.bounds(), radius, themed(IDLE_TAB));
                canvas.outline(canvas.bounds(), radius, themed(SEPARATOR), 1.0);
                if state.hover || state.pressed {
                    canvas.round(canvas.bounds(), radius, Rgba { a: 0.07, ..themed(TEXT) });
                }
            }
            if state.focused {
                canvas.outline(canvas.bounds(), radius, themed(TEXT), scale.max(1.0));
            }
            let (font, color) = if chosen {
                (Font::semibold(12.0 * scale), rgb(0xFFFFFF))
            } else {
                (Font::ui(12.0 * scale), ink(themed(TEXT)))
            };
            canvas.text(title, canvas.bounds(), &font, color, Align::Center);
        })
        .on_click(move || send(Command::Theme(appearance)));
        c.place(button.hwnd, left + (each + GAP) * index as f64, c.y, each, 24.0);
    }
    c.y += 32.0;
}

/// A program's name, for the list of excluded ones.
fn app_name(app: &App, id: &str) -> String {
    app.program_path(id).and_then(|path| system::description(&path)).unwrap_or_else(|| {
        // The password managers excluded from the start may not be installed.
        match id {
            "1password.exe" => "1Password",
            "bitwarden.exe" => "Bitwarden",
            "keepass.exe" => "KeePass",
            "keepassxc.exe" => "KeePassXC",
            "dashlane.exe" => "Dashlane",
            "lastpass.exe" => "LastPass",
            "protonpass.exe" => "Proton Pass",
            other => other,
        }
        .to_owned()
    })
}

pub struct SettingsView {
    pub page: ScrollPage,
    message: RefCell<String>,
    /// The destructive button waiting for a second press.
    confirm: RefCell<Option<Command>>,
    /// The "40%" beside the transparency slider.
    percent: Cell<isize>,
}

impl SettingsView {
    pub fn new(parent: HWND) -> SettingsView {
        SettingsView {
            page: ScrollPage::new(parent),
            message: RefCell::default(),
            confirm: RefCell::default(),
            percent: Cell::new(0),
        }
    }

    pub fn rebuild(&self, app: &App, scale: f64) {
        self.page.build(scale, |c| self.fill(c, app));
    }

    fn fill(&self, c: &mut Column, app: &App) {
        let scale = c.scale;
        let settings = app.settings();
        let width = c.width() - 2.0 * LEFT;
        let secondary = themed(SECONDARY_TEXT);

        heading(c, "General");
        let login = system::login_state();
        checkbox(c, "Open at login", login != LoginState::Off, Command::Login);
        if login == LoginState::NeedsApproval {
            note(c, "Switched off in Windows' startup settings.", ORANGE);
            buttons(c, vec![("Open Startup Settings", Command::StartupSettings)]);
        }
        // A panel of its own is simply quit; only the editor's can be switched off.
        if product().has_editor {
            checkbox(c, "Keep running in the system tray", true, Command::Tray);
            note(c, "Turning this off closes this panel and stops all background activity.", secondary);
        }

        heading(c, "Appearance");
        let look = app.look();
        theme_choice(c, look.appearance);
        row_title(c, "Glass");
        let shown = format!("{}%", look.transparency);
        let style = Style::new(12.0, secondary, plain());
        let (percent, _) = c.text_at(&shown, c.width() - LEFT - 38.0, c.y + 4.0, 38.0, style);
        self.percent.set(percent.0 as isize);
        c.slider("Glass", look.transparency, LEFT + 152.0, width - 192.0, |value| {
            // Shown while the slider is dragged, so the page is not rebuilt under it.
            super::with(|app| {
                let percent = value.clamp(0, 100) as u8;
                app.choose_transparency(percent);
                app.with_settings_view(|view| view.show_transparency(percent));
            });
        });
        c.y += 32.0;
        match glass_support() {
            GlassSupport::Yes => {
                let what = if product().has_editor { "the panel and the editor" } else { "the panel" };
                let content = format!("Frosted glass for {what}. 0% is solid; higher lets more show through.");
                note(c, &content, secondary);
            }
            GlassSupport::TurnedOff => note(
                c,
                "Windows stay solid while transparency effects are off in Windows Settings, or high contrast is on.",
                ORANGE,
            ),
            GlassSupport::No => {
                note(c, "Glass needs Windows 11, version 22H2 or later, so windows stay solid here.", secondary);
            }
        }

        heading(c, "Shortcuts");
        shortcut(c, app, Shortcut::Clipboard, "Clipboard history");
        shortcut(c, app, Shortcut::Notes, "Quick notes");
        if app.recording().is_some() {
            note(c, "Press the new keys. Esc cancels; Delete removes the shortcut.", secondary);
        }

        heading(c, "Clipboard history");
        checkbox(c, "Record what I copy", settings.clipboard_enabled, Command::Record);
        if settings.clipboard_enabled && companion_running() {
            let content = format!(
                "{} is running too and keeps a history of its own. Turn recording off in one of them if you only \
                 want one.",
                product().companion.name
            );
            note(c, &content, secondary);
        }
        if settings.clipboard_enabled {
            checkbox(c, "Pause recording", settings.paused, Command::Pause);
            let next = if app.ignoring_next_copy() { "Next copy will be ignored" } else { "Ignore Next Copy" };
            buttons(c, vec![(next, Command::IgnoreNext)]);
        }
        dropdown(c, "History size", SIZES, settings.max_items, Command::Size);
        dropdown(c, "Keep items for", AGES, settings.keep_days, Command::Keep);
        dropdown(c, "Order by", ORDERS, settings.sort, Command::Order);
        checkbox(c, "Paste straight away after choosing", settings.paste_automatically, Command::Paste);
        if settings.paste_automatically {
            note(c, "Windows doesn't allow pasting into apps run as administrator; those get a copy.", secondary);
        }

        heading(c, "Privacy");
        checkbox(c, "Skip things that look like passwords or keys", settings.skip_sensitive, Command::Sensitive);
        checkbox(c, "Clear history on quit (pins stay)", settings.clear_on_quit, Command::ClearOnQuit);
        note(c, "Never record copies from:", themed(TEXT));
        let scale_cell = std::rc::Rc::new(Cell::new(scale));
        for id in &settings.excluded_apps {
            let name = app_name(app, id);
            let style = Style::new(12.0, secondary, plain());
            let (label, _) = c.text_at(&name, LEFT + 8.0, c.y + 3.0, width - 40.0, style);
            tooltip(label, id);
            let removed = id.clone();
            let help = format!("Stop excluding {name}");
            let remove = symbol_button(c.view.hwnd, &help, "\u{E711}", 9.0, scale_cell.clone(), plain)
                .on_click(move || send(Command::RemoveApp(removed.clone())));
            tooltip(remove.hwnd, &help);
            c.place(remove.hwnd, c.width() - LEFT - 22.0, c.y, 22.0, 22.0);
            c.y += 24.0;
        }
        c.y += 4.0;
        buttons(c, vec![("Add App\u{2026}", Command::AddApp)]);

        note(c, "Never record text matching (one regular expression per line):", themed(TEXT));
        let style = (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VISIBLE.0 | WS_VSCROLL.0 | WS_TABSTOP.0;
        let patterns = settings.ignore_patterns.join("\r\n");
        let edit = create_control(w!("EDIT"), &patterns, style, WINDOW_EX_STYLE::default(), c.view.hwnd);
        set_font(edit, 12.0 * scale, 400);
        set_colors(edit, themed(TEXT), themed(EDITOR_BG));
        style_scrollbars(edit);
        c.place(edit, LEFT, c.y, width, 58.0);
        // Saved as they are typed.
        c.watch(edit, move || {
            let lines: Vec<String> =
                window_text(edit).lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect();
            super::with(|app| app.change_settings(|s| s.ignore_patterns = lines));
        });
        c.y += 66.0;
        if let Some(first) = settings.ignore_patterns.iter().find(|p| privacy::pattern_error(p).is_some()) {
            note(c, &format!("This pattern isn't valid and is not applied: {first}"), themed(DANGER));
        }

        heading(c, "Data");
        let confirm = self.confirm.borrow().clone();
        let clear = if confirm == Some(Command::Clear) { "Click Again to Clear" } else { "Clear History" };
        let all = if confirm == Some(Command::ClearAll) { "Click Again to Remove All" } else { "Clear Including Pins" };
        buttons(c, vec![(clear, Command::Clear), (all, Command::ClearAll)]);
        let name = product().name;
        let content = format!("Notes and clipboard history stay on this PC. {name} never sends them anywhere.");
        note(c, &content, secondary);
        let message = self.message.borrow().clone();
        if !message.is_empty() {
            note(c, &message, themed(DANGER));
        }
        buttons(c, vec![(&quit_title(), Command::Quit)]);
        c.y += 12.0;
    }

    fn show_transparency(&self, percent: u8) {
        set_text(HWND(self.percent.get() as *mut _), &format!("{percent}%"));
    }

    fn apply(&self, app: &App, command: Command) {
        // A destructive button must be pressed twice in a row.
        let confirmed = self.confirm.borrow_mut().take() == Some(command.clone());
        self.message.borrow_mut().clear();
        match command {
            Command::Login(on) => {
                if let Err(e) = system::set_open_at_login(on) {
                    *self.message.borrow_mut() = format!("Couldn't change the startup setting: {e}");
                }
            }
            Command::Tray(on) => {
                if !on {
                    return app.disable_background();
                }
            }
            Command::Record(on) => app.change_settings(|s| {
                s.clipboard_enabled = on;
                s.paused = false;
            }),
            Command::Pause(on) => app.change_settings(|s| s.paused = on),
            Command::Paste(on) => app.change_settings(|s| s.paste_automatically = on),
            Command::Sensitive(on) => app.change_settings(|s| s.skip_sensitive = on),
            Command::ClearOnQuit(on) => app.change_settings(|s| s.clear_on_quit = on),
            Command::IgnoreNext => app.ignore_next_copy(),
            Command::Size(value) => app.change_settings(|s| s.max_items = value),
            Command::Keep(value) => app.change_settings(|s| s.keep_days = value),
            Command::Order(value) => app.change_settings(|s| s.sort = value),
            Command::AddApp => {
                app.set_modal(true);
                let chosen = app.panel().map_or_else(Vec::new, |owner| {
                    let title = format!("Choose apps whose copies {} should never record", product().name);
                    choose_files(owner, &title, &[("Programs", "*.exe")])
                });
                for path in chosen {
                    let path = path.to_string_lossy().into_owned();
                    let id = system::file_name(&path).to_lowercase();
                    app.remember_program(&id, &path);
                    app.change_settings(|s| {
                        if !s.excluded_apps.contains(&id) {
                            s.excluded_apps.push(id);
                        }
                    });
                }
                app.set_modal(false);
            }
            Command::RemoveApp(id) => app.change_settings(|s| s.excluded_apps.retain(|a| *a != id)),
            Command::Clear | Command::ClearAll => {
                if confirmed {
                    app.clear_history(command == Command::ClearAll);
                } else {
                    *self.confirm.borrow_mut() = Some(command);
                }
            }
            Command::Quit => return app.quit(),
            Command::StartupSettings => system::open_startup_settings(),
            Command::Shortcut(which) => return app.start_recording(which),
            // Shows the new colors, this page's included.
            Command::Theme(appearance) => return app.choose_appearance(appearance),
        }
        app.refresh_settings();
    }
}
