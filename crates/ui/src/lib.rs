//! Small native building blocks shared by the editor and the menu bar / tray helper:
//! colors, buttons, preferences and the messages the two programs send each other.

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod win;

/// The editor's identifier. The helper's is the same with [`PANEL_SUFFIX`].
pub const APP_ID: &str = "com.blankr.app";
pub const PANEL_SUFFIX: &str = ".panel";

/// Preference keys both programs use.
pub mod keys {
    pub const DARK_MODE: &str = "isDarkMode";
    /// The menu bar / tray helper is wanted.
    pub const RUN_IN_BACKGROUND: &str = "runInBackground";
    /// The version of the helper that is running, so the editor can replace an old one.
    pub const PANEL_VERSION: &str = "panelVersion";
}

/// Messages between the editor and the helper.
pub mod messages {
    /// Editor → helper. The value is "notes", "clipboard" or empty for the last tab.
    pub const SHOW_PANEL: &str = "showPanel";
    /// Editor → helper.
    pub const QUIT_PANEL: &str = "quitPanel";
    /// Either way: the light/dark choice changed.
    pub const THEME_CHANGED: &str = "themeChanged";
    /// Helper → editor: "run in menu bar" was switched.
    pub const BACKGROUND_CHANGED: &str = "backgroundChanged";
}
