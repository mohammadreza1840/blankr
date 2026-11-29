//! Blankr.'s menu bar / tray panel as a program of its own, shipped inside Blankr.

#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    blankr_panel::run(&blankr_panel::BLANKR);
}
