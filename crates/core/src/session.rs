//! Remembers open tabs between launches: `session.json` plus one snapshot per tab. The JSON
//! is the same as earlier versions of Blankr. wrote, so tabs carry over on update.

use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Seconds between 1970 and 2001, the origin of the stored modification dates.
const REFERENCE_DATE: f64 = 978_307_200.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabRecord {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    pub owns_file: bool,
    pub is_dirty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_modification_date: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_editing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wraps_lines: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub tabs: Vec<TabRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_tab_id: Option<String>,
}

pub struct SessionStore {
    directory: PathBuf,
}

impl SessionStore {
    /// `directory` is the app's data folder.
    pub fn new(directory: PathBuf) -> Self {
        SessionStore { directory }
    }

    fn session_path(&self) -> PathBuf {
        self.directory.join("session.json")
    }

    fn snapshots(&self) -> PathBuf {
        self.directory.join("Snapshots")
    }

    /// Only well-formed ids name a snapshot, so a damaged session file cannot point elsewhere.
    fn snapshot_path(&self, id: &str) -> Option<PathBuf> {
        let safe = !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
        safe.then(|| self.snapshots().join(format!("{id}.archive")))
    }

    pub fn load(&self) -> Option<Session> {
        let path = self.session_path();
        let data = std::fs::read(&path).ok()?;
        match serde_json::from_slice(&data) {
            Ok(session) => Some(session),
            Err(_) => {
                // Keep an unreadable session for recovery instead of overwriting it.
                let _ = std::fs::copy(&path, path.with_extension("json.unreadable"));
                None
            }
        }
    }

    pub fn read_snapshot(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.snapshot_path(id)?).ok()
    }

    pub fn write_snapshot(&self, id: &str, data: &[u8]) -> io::Result<()> {
        let path = self.snapshot_path(id).ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(self.snapshots())?;
        atomic_write(&path, data)
    }

    /// Writes the session, then drops snapshots of tabs that are gone.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let data = serde_json::to_vec(session).map_err(io::Error::other)?;
        atomic_write(&self.session_path(), &data)?;
        let keep: HashSet<String> = session.tabs.iter().map(|t| format!("{}.archive", t.id)).collect();
        if let Ok(entries) = std::fs::read_dir(self.snapshots()) {
            for entry in entries.flatten() {
                if !entry.file_name().to_str().is_some_and(|name| keep.contains(name)) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Ok(())
    }
}

/// Replaces a file's contents without ever leaving it half written. Keeps the file's
/// permissions, and writes through a symbolic link rather than replacing it.
pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    let target = match path.symlink_metadata() {
        Ok(meta) if meta.is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_owned(),
    };
    let directory = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let temporary = directory.join(format!(".blankr-{}.tmp", new_id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(data)?;
        if let Ok(meta) = std::fs::metadata(&target) {
            if meta.permissions().readonly() {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            file.set_permissions(meta.permissions())?;
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// A file's modification date in the stored form.
pub fn modification_date(path: &Path) -> Option<f64> {
    let modified: SystemTime = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs_f64() - REFERENCE_DATE)
}

/// A random identifier in the usual UUID form.
pub fn new_id() -> String {
    // Each `RandomState` is seeded differently from the operating system's randomness.
    let half = || {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        hasher.finish()
    };
    let (a, b) = (half(), half());
    format!(
        "{:08X}-{:04X}-4{:03X}-{:04X}-{:012X}",
        a >> 32,
        (a >> 16) & 0xFFFF,
        a & 0x0FFF,
        0x8000 | ((b >> 48) & 0x3FFF),
        b & 0xFFFF_FFFF_FFFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::temp_dir;

    /// Exactly what the previous (Swift) version wrote.
    #[test]
    fn reads_sessions_from_earlier_versions() {
        let json = r#"{"tabs":[{"id":"9EF81AE2-1802-4508-9F50-19DA0B1F24AF","filePath":"\/Users\/x\/a.txt","ownsFile":true,"isDirty":false,"fileModificationDate":814101637.25,"isEditing":false,"wrapsLines":false},{"id":"3422429A-24D9-4AD8-82D6-A9513C1B3C8B","customTitle":"Plan","ownsFile":false,"isDirty":true}],"selectedTabId":"3422429A-24D9-4AD8-82D6-A9513C1B3C8B"}"#;
        let session: Session = serde_json::from_str(json).unwrap();
        assert_eq!(session.tabs.len(), 2);
        assert_eq!(session.tabs[0].file_path.as_deref(), Some("/Users/x/a.txt"));
        assert_eq!(session.tabs[0].file_modification_date, Some(814101637.25));
        assert_eq!(session.tabs[1].custom_title.as_deref(), Some("Plan"));
        assert_eq!(session.selected_tab_id.as_deref(), Some(session.tabs[1].id.as_str()));
        let again: Session = serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(again, session);
    }

    #[test]
    fn saves_loads_and_prunes() {
        let dir = temp_dir("session");
        let store = SessionStore::new(dir.clone());
        assert!(store.load().is_none());
        store.write_snapshot("A", b"a").unwrap();
        store.write_snapshot("B", b"b").unwrap();
        let session = Session { tabs: vec![TabRecord { id: "A".into(), ..Default::default() }], selected_tab_id: None };
        store.save(&session).unwrap();
        assert_eq!(store.load(), Some(session));
        assert_eq!(store.read_snapshot("A").as_deref(), Some(&b"a"[..]));
        assert_eq!(store.read_snapshot("B"), None);
        assert!(store.write_snapshot("../x", b"").is_err());
    }

    #[test]
    fn keeps_a_copy_of_a_damaged_session() {
        let dir = temp_dir("damaged");
        std::fs::write(dir.join("session.json"), "{oops").unwrap();
        assert!(SessionStore::new(dir.clone()).load().is_none());
        assert_eq!(std::fs::read_to_string(dir.join("session.json.unreadable")).unwrap(), "{oops");
    }

    #[test]
    fn writes_atomically_keeping_permissions_and_links() {
        let dir = temp_dir("atomic");
        let file = dir.join("a.sh");
        atomic_write(&file, b"one").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            let link = dir.join("link.sh");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            atomic_write(&link, b"two").unwrap();
            assert!(link.symlink_metadata().unwrap().is_symlink());
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
            assert_eq!(std::fs::read(&file).unwrap(), b"two");
        }
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn ids_look_like_uuids_and_differ() {
        let (a, b) = (new_id(), new_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(a.matches('-').count(), 4);
        assert_eq!(&a[14..15], "4");
    }
}
