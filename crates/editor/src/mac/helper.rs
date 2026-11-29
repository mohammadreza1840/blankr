//! Starting, showing and stopping the menu bar helper, a small second program inside the
//! app bundle that holds Quick Notes and Clipboard History.

use std::path::PathBuf;

use blankr_core::VERSION;
use blankr_ui::mac::{Prefs, after, editor_id, ns, post};
use blankr_ui::{PANEL_SUFFIX, keys, messages};
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSURL};

const BUNDLE: &str = "Contents/Library/LoginItems/BlankrPanel.app";

fn bundle() -> Option<PathBuf> {
    let app = NSBundle::mainBundle().bundlePath().to_string();
    Some(PathBuf::from(app).join(BUNDLE)).filter(|p| p.is_dir())
}

fn running() -> bool {
    let id = ns(&format!("{}{PANEL_SUFFIX}", editor_id()));
    NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).count() > 0
}

/// Starts the helper without bringing it forward. `show` opens its panel as it starts.
fn launch(show: Option<&str>) {
    let Some(path) = bundle() else { return };
    let url = NSURL::fileURLWithPath_isDirectory(&ns(&path.to_string_lossy()), true);
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    configuration.setActivates(false);
    configuration.setAddsToRecentItems(false);
    // A test copy running in a scratch home hands that home to its helper.
    if let Some(home) = std::env::var_os("CFFIXED_USER_HOME") {
        let value = ns(&home.to_string_lossy());
        configuration.setEnvironment(&NSDictionary::from_slices(&[&*ns("CFFIXED_USER_HOME")], &[&*value]));
    }
    if let Some(tab) = show {
        let arguments = [ns("--show"), ns(tab)];
        configuration.setArguments(&NSArray::from_retained_slice(&arguments));
    }
    NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(&url, &configuration, None);
}

/// At editor launch: start the helper if it is wanted, and replace one left over from an
/// older version.
pub fn sync(prefs: &Prefs) {
    if prefs.bool(keys::RUN_IN_BACKGROUND) != Some(true) {
        return;
    }
    if !running() {
        launch(None);
    } else if prefs.string(keys::PANEL_VERSION).as_deref() != Some(VERSION) {
        post(messages::QUIT_PANEL, "update");
        after(1.5, || launch(None));
    }
}

pub fn set_enabled(prefs: &Prefs, enabled: bool) {
    prefs.set_bool(keys::RUN_IN_BACKGROUND, enabled);
    if !enabled {
        // The helper also removes itself from the login items.
        post(messages::QUIT_PANEL, "disabled");
    } else if !running() {
        launch(None);
    }
}

/// Opens the panel, switching the helper on if it was off.
pub fn show_panel(prefs: &Prefs) {
    prefs.set_bool(keys::RUN_IN_BACKGROUND, true);
    if running() {
        post(messages::SHOW_PANEL, "");
    } else {
        launch(Some(""));
    }
}
