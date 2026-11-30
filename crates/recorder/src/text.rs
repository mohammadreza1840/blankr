//! The Recorder's words, so that both systems say the same.

pub const TAB: &str = "Recorder";

// Choosing what to record.
pub const SCREEN_RECORDING: &str = "Screen Recording";
pub const AUDIO_RECORDING: &str = "Audio Recording";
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
pub const ABOUT_AUDIO: &str = "Records your default microphone and saves an M4A to your Desktop.";

// While recording.
pub const STARTING: &str = "Starting\u{2026}";
pub const RECORDING: &str = "Recording";
pub const PAUSED: &str = "Paused";
pub const PAUSE: &str = "Pause";
pub const RESUME: &str = "Resume";
pub const STOP: &str = "Stop";
pub const SAVING: &str = "Saving\u{2026}";
pub const NOT_RECORDED: &str = "This panel never appears in the video.";
/// The same place, while sound is recorded.
pub const CARRIES_ON: &str = "Recording carries on if you close the panel.";
/// What the level display shows.
pub const LEVEL: &str = "Microphone level";

// Afterwards.
pub const SAVED: &str = "Saved to your Desktop";
pub const SHOW_MAC: &str = "Show in Finder";
pub const SHOW_WINDOWS: &str = "Show in folder";
pub const RECOVERED: &str = "An unfinished recording was saved to your Desktop";
/// Over the reason, when a recording ended by itself and what there was is saved.
pub const CUT_SHORT: &str = "Saved, but the recording ended early";
pub const FAILED: &str = "The recording couldn\u{2019}t be saved";
pub const NOT_STARTED: &str = "Recording couldn\u{2019}t start";
/// After the reason, when the recording is still there to be saved.
pub const KEPT: &str = "It is kept, and saving it is tried again when the app next starts.";

// The microphone.
pub const NO_MICROPHONE: &str = "No microphone was found.";
pub const MICROPHONE_GONE: &str = "The microphone was disconnected.";
pub const MICROPHONE_SILENT: &str = "The microphone stopped sending sound.";
pub const MICROPHONE_BUSY: &str = "Another program is using the microphone on its own. Close it, then try again.";
pub const MICROPHONE_NOT_ANSWERING: &str = "The microphone didn\u{2019}t answer. Check it, then try again.";
pub const MICROPHONE_TITLE: &str = "Microphone permission needed";
pub const MICROPHONE_HELP_WINDOWS: &str = "Turn on microphone access, for desktop apps too, under Settings \u{2192} \
     Privacy & security \u{2192} Microphone, then try again.";

/// What to do about the microphone permission on macOS; `program` is how it lists the
/// app.
pub fn microphone_help(program: &str) -> String {
    format!("Allow {program} under Privacy & Security \u{2192} Microphone, then try again.")
}

// macOS permission.
pub const PERMISSION_TITLE: &str = "Screen Recording permission needed";
pub const ALLOW: &str = "Open Settings";

/// What to do about the permission; `program` is how macOS lists the app.
pub fn permission_help(program: &str) -> String {
    format!(
        "Allow {program} under Privacy & Security \u{2192} Screen & System Audio Recording, then quit and \
         reopen it. If it is already listed after an update, remove it and add it again."
    )
}
