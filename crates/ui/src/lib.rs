//! Small native building blocks shared by the editor and the menu bar / tray panel:
//! which app this is, colors, buttons, preferences and the messages programs send each
//! other.

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod win;

mod product;

pub use product::{BLANKR, BUDDI, Companion, PANEL_SUFFIX, Product, product, set_product};

#[cfg(any(target_os = "macos", windows))]
mod look;
#[cfg(any(target_os = "macos", windows))]
pub use look::{save_look, saved_look};

/// Preference keys the editor and the panel share.
pub mod keys {
    /// "system", "light" or "dark".
    pub const APPEARANCE: &str = "appearance";
    /// How see-through the windows are, from 0 (solid) to 100.
    pub const GLASS_TRANSPARENCY: &str = "glassTransparency";
    /// The menu bar / tray helper is wanted.
    pub const RUN_IN_BACKGROUND: &str = "runInBackground";
    /// The version of the helper that is running, so the editor can replace an old one.
    pub const PANEL_VERSION: &str = "panelVersion";
}

/// Messages between the editor and the panel.
pub mod messages {
    /// Editor → panel. The value is "notes", "clipboard" or empty for the last tab.
    pub const SHOW_PANEL: &str = "showPanel";
    /// Editor → panel.
    pub const QUIT_PANEL: &str = "quitPanel";
    /// The theme or the glass was changed in one program, for the other to show. The
    /// value is a `Look` message. Separate names, so a program never hears itself.
    pub const LOOK_FROM_PANEL: &str = "lookFromPanel";
    pub const LOOK_FROM_EDITOR: &str = "lookFromEditor";
    /// Panel → editor: "run in menu bar" was switched.
    pub const BACKGROUND_CHANGED: &str = "backgroundChanged";
}
