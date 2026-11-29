//! Where files live.

use std::path::PathBuf;

use objc2_foundation::{NSSearchPathDirectory, NSSearchPathDomainMask, NSSearchPathForDirectoriesInDomains};

/// One of the user's standard folders.
pub fn user_directory(directory: NSSearchPathDirectory) -> Option<PathBuf> {
    let paths = NSSearchPathForDirectoriesInDomains(directory, NSSearchPathDomainMask::UserDomainMask, true);
    paths.firstObject().map(|p| PathBuf::from(p.to_string()))
}

/// The app's own folder, holding the panel's data and, for blankr., the editor's
/// session.
pub fn data_directory() -> PathBuf {
    user_directory(NSSearchPathDirectory::ApplicationSupportDirectory)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(crate::product().folder)
}
