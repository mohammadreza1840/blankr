//! The menu bar (macOS) or system tray (Windows) helper: Quick Notes and Clipboard
//! History, without the editor window.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
    #[cfg(windows)]
    win::run();
    #[cfg(not(any(target_os = "macos", windows)))]
    eprintln!("Blankr. runs on macOS and Windows.");
}
