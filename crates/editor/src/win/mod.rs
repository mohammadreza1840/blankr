//! The Windows editor: starting up, keeping to one copy, and the messages that reach it.

mod app;
mod attachments;
mod find;
mod gutter;
mod helper;
mod overlays;
mod platform;
mod preview;
mod sidepanel;
mod tabbar;
mod titlebar;

use std::cell::OnceCell;
use std::path::PathBuf;
use std::rc::Rc;

use app::App;
use blankr_ui::messages;
use blankr_ui::win::{
    app_id, listen, message_loop, observe, post, quit_programs, running, single_instance, start_up, wait_until,
};

/// Between two copies of the editor: files for the one already running.
const OPEN_FILES: &str = "openFiles";
const SHOW: &str = "show";
/// From the installer, before it replaces the program.
const QUIT: &str = "quit";

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

/// Runs `action` on the editor, once it exists.
fn with<R>(action: impl FnOnce(&App) -> R) -> Option<R> {
    let app = APP.with(|app| app.get().cloned())?;
    Some(action(&app))
}

pub fn run() {
    start_up();
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.iter().any(|a| a == "--quit") {
        quit_programs(&[("editor", QUIT, ""), ("panel", messages::QUIT_PANEL, "update")]);
        return;
    }
    let files: Vec<PathBuf> = arguments
        .iter()
        .filter(|a| !a.to_string_lossy().starts_with("--"))
        .filter_map(|a| std::path::absolute(a).ok())
        .collect();
    let Some(_instance) = single_instance(&format!("{}.editor", app_id())) else {
        wait_until(|| running("editor"));
        let names: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
        post("editor", OPEN_FILES, &names.join("\n"));
        post("editor", SHOW, "");
        return;
    };
    listen("editor");
    observe(OPEN_FILES, |value| {
        let files: Vec<PathBuf> = value.lines().map(PathBuf::from).collect();
        with(|app| app.open_files(&files));
    });
    observe(SHOW, |_| {
        with(App::show_window);
    });
    observe(QUIT, |_| {
        with(App::close);
    });
    observe(messages::LOOK_FROM_PANEL, |look| {
        with(|app| app.look_received(&look));
    });
    observe(messages::BACKGROUND_CHANGED, |_| {});
    #[cfg(feature = "test-hooks")]
    {
        // The same as choosing in the side panel's menu, or moving the panel's slider.
        observe("testTheme", |value| {
            with(|app| app.choose_appearance(blankr_core::theme::Appearance::from_key(&value)));
        });
        observe("testGlass", |value| {
            with(|app| app.choose_transparency(value.parse().unwrap_or(0)));
        });
        // As Ctrl+H does.
        observe("testReplace", |_| {
            with(App::open_replace);
        });
    }

    let app = Rc::new(App::new(app::create_window()));
    APP.with(|slot| {
        let _ = slot.set(app);
    });
    with(|app| app.start(&files));
    message_loop(|message| with(|app| app.accelerator(message)) == Some(true));
}
