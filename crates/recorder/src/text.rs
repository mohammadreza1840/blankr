//! The Screen Recorder's words, so that both systems say the same.

pub const TAB: &str = "Screen Recorder";

// Choosing what to record.
pub const WHOLE_SCREEN: &str = "Entire screen";
pub const AREA: &str = "Selected area";
/// Shown only when more than one screen is connected.
pub const DISPLAY: &str = "Display";
pub const RECORD: &str = "Record";
pub const SELECT_AREA: &str = "Select area";
/// Over the dimmed screen while an area is dragged.
pub const DRAG_HINT_MAC: &str = "Drag to choose an area. Press Return to record, Esc to cancel.";
pub const DRAG_HINT_WINDOWS: &str = "Drag to choose an area. Press Enter to record, Esc to cancel.";
pub const CANCEL: &str = "Cancel";
/// Under the Record button.
pub const ABOUT: &str = "Saves an MP4 to your Desktop, up to 1440p, without sound.";

// While recording.
pub const STARTING: &str = "Starting\u{2026}";
pub const RECORDING: &str = "Recording";
pub const PAUSED: &str = "Paused";
pub const PAUSE: &str = "Pause";
pub const RESUME: &str = "Resume";
pub const STOP: &str = "Stop";
pub const SAVING: &str = "Saving\u{2026}";
pub const NOT_RECORDED: &str = "This panel never appears in the video.";

// Afterwards.
pub const SAVED: &str = "Saved to your Desktop";
pub const SHOW_MAC: &str = "Show in Finder";
pub const SHOW_WINDOWS: &str = "Show in folder";
pub const RECOVERED: &str = "An unfinished recording was saved to your Desktop";
pub const FAILED: &str = "The recording couldn\u{2019}t be saved";
/// After the reason, when the recording is still there to be saved.
pub const KEPT: &str = "It is kept, and saving it is tried again when the app next starts.";

// macOS permission.
pub const PERMISSION_TITLE: &str = "Screen Recording permission needed";
pub const ALLOW: &str = "Open Settings";

/// What to do about the permission; `program` is how macOS lists this panel.
pub fn permission_help(program: &str) -> String {
    format!(
        "Allow {program} under Privacy & Security \u{2192} Screen & System Audio Recording, then quit and \
         reopen it. If it is already listed after an update, remove it and add it again."
    )
}
