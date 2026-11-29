//! Storage for Quick Notes and Clipboard History: two SQLite files that live beside the
//! editor's session, so they survive restarts and updates. Only the menu bar / tray helper
//! uses this crate; nothing here ever talks to the network.

pub mod clipboard;
mod db;
pub mod notes;
pub mod privacy;
pub mod search;
pub mod settings;

pub use clipboard::{Clip, Clipboard, Item, Kind};
pub use notes::{Note, Notes};
pub use settings::{Hotkey, Settings, Sort, Tab};

use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Database(rusqlite::Error),
    Io(std::io::Error),
    /// The file was written by a newer version of the app and is left untouched.
    TooNew,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Database(e) => write!(f, "{e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::TooNew => write!(f, "This data was saved by a newer version of this app."),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Database(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// Seconds since 1970, the unit every stored time uses.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
pub(crate) fn temp_dir(name: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    // Beside the test program, in the build folder: nothing is left elsewhere.
    let scratch = std::env::current_exe().unwrap().with_file_name("scratch");
    let dir = scratch.join(format!("{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}
