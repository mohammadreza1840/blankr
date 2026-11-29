//! Starting, showing and stopping the tray helper, a small second program installed beside
//! the editor that holds Quick Notes, Clipboard History and the other utilities.

use std::path::PathBuf;
use std::process::Command;

use blankr_core::VERSION;
use blankr_ui::win::{Prefs, after, post, running};
use blankr_ui::{keys, messages, product};

const PANEL: &str = "panel";

fn program() -> Option<PathBuf> {
    let beside = std::env::current_exe().ok()?.with_file_name("blankrPanel.exe");
    beside.is_file().then_some(beside)
}

/// Starts the helper without bringing it forward. `show` opens its panel as it starts.
fn launch(show: Option<&str>) {
    let Some(path) = program() else { return };
    let mut command = Command::new(path);
    if let Some(tab) = show {
        command.args(["--show", tab]);
    }
    if let Err(error) = command.spawn() {
        eprintln!("{} could not start the tray helper: {error}", product().name);
    }
}

/// At editor launch: start the helper if it is wanted, and replace one left over from an
/// older version.
pub fn sync(prefs: &Prefs) {
    if prefs.bool(keys::RUN_IN_BACKGROUND) != Some(true) {
        return;
    }
    if !running(PANEL) {
        launch(None);
    } else if prefs.string(keys::PANEL_VERSION).as_deref() != Some(VERSION) {
        post(PANEL, messages::QUIT_PANEL, "update");
        after(1.5, || launch(None));
    }
}

pub fn set_enabled(prefs: &Prefs, enabled: bool) {
    prefs.set_bool(keys::RUN_IN_BACKGROUND, enabled);
    if !enabled {
        // The helper also removes itself from the programs that start with Windows.
        post(PANEL, messages::QUIT_PANEL, "disabled");
    } else if !running(PANEL) {
        launch(None);
    }
}

/// Opens the panel, switching the helper on if it was off.
pub fn show_panel(prefs: &Prefs) {
    prefs.set_bool(keys::RUN_IN_BACKGROUND, true);
    if running(PANEL) {
        post(PANEL, messages::SHOW_PANEL, "");
    } else {
        launch(Some(""));
    }
}
