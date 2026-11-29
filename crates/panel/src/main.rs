//! The menu bar (macOS) or system tray (Windows) helper: Quick Notes and Clipboard
//! History, without the editor window.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod mac;

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
}
