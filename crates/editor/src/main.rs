//! Blankr., the editor.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod mac;

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
    #[cfg(not(any(target_os = "macos", windows)))]
    eprintln!("Blankr. runs on macOS and Windows.");
}
