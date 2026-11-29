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
    /// How see-through both programs' windows are, from 0 (solid) to 100.
    pub const GLASS_TRANSPARENCY: &str = "glassTransparency";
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
    /// Helper → editor: the glass transparency changed. The value is the new percentage.
    pub const APPEARANCE_CHANGED: &str = "appearanceChanged";
    /// Helper → editor: "run in menu bar" was switched.
    pub const BACKGROUND_CHANGED: &str = "backgroundChanged";
}
