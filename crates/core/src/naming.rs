//! Where untitled and renamed notes land on disk. Nothing is ever overwritten.

use std::path::{Path, PathBuf};

/// A tab title as a file name, or `None` when it should not name a file.
pub fn sanitized_file_name(title: Option<&str>) -> Option<String> {
    let mut cleaned = title?.trim().replace(['/', ':'], "-");
    if cfg!(windows) {
        // Characters and device names Windows refuses.
        cleaned = cleaned
            .chars()
            .map(|c| if matches!(c, '\\' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '-' } else { c })
            .collect();
        cleaned = cleaned.trim_end_matches(['.', ' ']).to_owned();
        let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| c.is_ascii_digit()));
        if reserved {
            cleaned.insert(0, '_');
        }
    }
    // Leave room for " 2.txt" within the 255-byte name limit of both file systems.
    while cleaned.len() > 200 {
        cleaned.pop();
    }
    if cleaned.is_empty() || cleaned == "Untitled" || cleaned.starts_with('.') {
        return None;
    }
    Some(cleaned)
}

/// A path in `directory` that doesn't exist yet: "Notes.txt", then "Notes 2.txt", "Notes 3.txt"…
/// `ignoring` lets a file keep its own name when it is being renamed in place.
pub fn unique_path(directory: &Path, base: &str, ext: &str, ignoring: Option<&Path>) -> PathBuf {
    let mut candidate = directory.join(format!("{base}.{ext}"));
    let mut n = 2;
    // symlink_metadata, so a dangling link also counts as taken.
    while candidate.symlink_metadata().is_ok() && Some(candidate.as_path()) != ignoring {
        candidate = directory.join(format!("{base} {n}.{ext}"));
        n += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes() {
        assert_eq!(sanitized_file_name(Some("  a/b:c ")).as_deref(), Some("a-b-c"));
        assert_eq!(sanitized_file_name(Some("Untitled")), None);
        assert_eq!(sanitized_file_name(Some(".hidden")), None);
        assert_eq!(sanitized_file_name(Some("   ")), None);
        assert_eq!(sanitized_file_name(None), None);
        assert!(sanitized_file_name(Some(&"é".repeat(400))).unwrap().len() <= 200);
    }

    #[test]
    fn never_reuses_an_existing_name() {
        let dir = crate::workspace::tests::temp_dir("unique");
        std::fs::write(dir.join("Notes.txt"), "x").unwrap();
        std::fs::write(dir.join("Notes 2.txt"), "x").unwrap();
        assert_eq!(unique_path(&dir, "Notes", "txt", None), dir.join("Notes 3.txt"));
        assert_eq!(unique_path(&dir, "Notes", "txt", Some(&dir.join("Notes.txt"))), dir.join("Notes.txt"));
    }
}
