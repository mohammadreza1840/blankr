//! Quick Notes. Every change is committed to disk as it happens; deleting only hides a
//! note, so it can be undone and is kept for 30 days.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::db::{self, Schema};
use crate::settings::Settings;
use crate::{Result, now};

const SCHEMA: Schema = Schema {
    version: 1,
    sql: "CREATE TABLE IF NOT EXISTS notes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT,
            body TEXT NOT NULL DEFAULT '',
            position INTEGER NOT NULL,
            created INTEGER NOT NULL,
            updated INTEGER NOT NULL,
            caret INTEGER NOT NULL DEFAULT 0,
            deleted_at INTEGER
          );
          CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    durable: true,
};

const KEEP_DELETED: i64 = 30 * 86_400;
const BACKUP_EVERY: u64 = 86_400;
const SELECTED: &str = "selected_note";
const SETTINGS: &str = "settings";

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: i64,
    /// A name the user gave it; otherwise the first line stands in.
    pub title: Option<String>,
    pub body: String,
    /// The insertion point, in UTF-16 units.
    pub caret: i64,
    pub updated: i64,
}

impl Note {
    /// What the note's tab is labelled: its name, else its first line, else "New note".
    pub fn label(&self) -> String {
        if let Some(t) = self.title.as_deref().filter(|t| !t.is_empty()) {
            return t.to_owned();
        }
        let line = self
            .body
            .lines()
            .map(|l| l.trim().trim_start_matches(['\u{2610}', '\u{2611}', '#', '-', '*']).trim())
            .find(|l| !l.is_empty());
        match line {
            Some(l) => {
                let mut label: String = l.chars().take(24).collect();
                if l.chars().nth(24).is_some() {
                    label.push('\u{2026}');
                }
                label
            }
            None => "New note".to_owned(),
        }
    }
}

pub struct Notes {
    conn: Connection,
    backup: PathBuf,
}

impl Notes {
    pub fn open(directory: &Path) -> Result<Notes> {
        let backup = directory.join("notes.backup.db");
        let conn = db::open(&directory.join("notes.db"), &SCHEMA, Some(&backup))?;
        let notes = Notes { conn, backup };
        notes.purge_deleted(now())?;
        Ok(notes)
    }

    /// The notes in tab order.
    pub fn list(&self) -> Result<Vec<Note>> {
        let mut statement = self.conn.prepare(
            "SELECT id, title, body, caret, updated FROM notes WHERE deleted_at IS NULL ORDER BY position, id",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(Note { id: r.get(0)?, title: r.get(1)?, body: r.get(2)?, caret: r.get(3)?, updated: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds an empty note at the end and selects it.
    pub fn create(&self) -> Result<i64> {
        let at = now();
        self.conn.execute(
            "INSERT INTO notes (position, created, updated)
             VALUES ((SELECT COALESCE(MAX(position), 0) + 1 FROM notes), ?1, ?1)",
            [at],
        )?;
        let id = self.conn.last_insert_rowid();
        self.select(id)?;
        Ok(id)
    }

    pub fn save(&self, id: i64, body: &str, caret: i64) -> Result<()> {
        // `updated` moves only when the text does, not when the cursor does.
        self.conn.execute(
            "UPDATE notes SET updated = CASE WHEN body = ?2 THEN updated ELSE ?4 END, body = ?2, caret = ?3 WHERE id = ?1",
            params![id, body, caret, now()],
        )?;
        Ok(())
    }

    pub fn rename(&self, id: i64, title: &str) -> Result<()> {
        let title = Some(title.trim()).filter(|t| !t.is_empty());
        self.conn.execute("UPDATE notes SET title = ?2, updated = ?3 WHERE id = ?1", params![id, title, now()])?;
        Ok(())
    }

    /// Hides a note; [`Notes::restore`] brings it back.
    pub fn delete(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE notes SET deleted_at = ?2 WHERE id = ?1", params![id, now()])?;
        Ok(())
    }

    pub fn restore(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE notes SET deleted_at = NULL WHERE id = ?1", [id])?;
        self.select(id)
    }

    fn purge_deleted(&self, at: i64) -> Result<()> {
        self.conn.execute("DELETE FROM notes WHERE deleted_at <= ?1", [at - KEEP_DELETED])?;
        Ok(())
    }

    pub fn selected(&self) -> Result<Option<i64>> {
        Ok(self.value(SELECTED)?.and_then(|v| v.parse().ok()))
    }

    pub fn select(&self, id: i64) -> Result<()> {
        self.set_value(SELECTED, &id.to_string())
    }

    fn value(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    fn set_value(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// The panel's settings, or the defaults.
    /// What was saved, if anything has been.
    pub fn saved_settings(&self) -> Result<Option<Settings>> {
        Ok(self.value(SETTINGS)?.and_then(|v| serde_json::from_str(&v).ok()))
    }

    pub fn settings(&self) -> Result<Settings> {
        Ok(self.saved_settings()?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        let json = serde_json::to_string(settings).map_err(std::io::Error::other)?;
        self.set_value(SETTINGS, &json)
    }

    /// Refreshes the backup copy once a day. Call when idle.
    pub fn back_up_if_due(&self) -> Result<()> {
        let fresh = std::fs::metadata(&self.backup)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age.as_secs() < BACKUP_EVERY);
        if fresh {
            return Ok(());
        }
        db::back_up(&self.conn, &self.backup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_dir;

    #[test]
    fn keeps_notes_selection_and_caret_across_reopening() {
        let dir = temp_dir("notes");
        let (a, b) = {
            let notes = Notes::open(&dir).unwrap();
            assert!(notes.list().unwrap().is_empty());
            let a = notes.create().unwrap();
            let b = notes.create().unwrap();
            notes.save(a, "alpha \u{2610}", 3).unwrap();
            notes.rename(b, "  Second ").unwrap();
            notes.select(a).unwrap();
            (a, b)
        };
        let notes = Notes::open(&dir).unwrap();
        let list = notes.list().unwrap();
        assert_eq!(list.iter().map(|n| n.id).collect::<Vec<_>>(), [a, b]);
        assert_eq!((list[0].body.as_str(), list[0].caret), ("alpha \u{2610}", 3));
        assert_eq!(list[1].label(), "Second");
        assert_eq!(notes.selected().unwrap(), Some(a));
    }

    #[test]
    fn labels_notes_from_their_first_line() {
        let note = |body: &str| Note { id: 1, title: None, body: body.into(), caret: 0, updated: 0 }.label();
        assert_eq!(note(""), "New note");
        assert_eq!(note("\n  \u{2610} Buy milk\nmore"), "Buy milk");
        assert_eq!(note(&"é".repeat(40)), format!("{}\u{2026}", "é".repeat(24)));
    }

    #[test]
    fn deleting_can_be_undone_until_purged() {
        let dir = temp_dir("delete");
        let notes = Notes::open(&dir).unwrap();
        let id = notes.create().unwrap();
        notes.save(id, "keep me", 0).unwrap();
        notes.delete(id).unwrap();
        assert!(notes.list().unwrap().is_empty());
        notes.purge_deleted(now()).unwrap();
        notes.restore(id).unwrap();
        assert_eq!(notes.list().unwrap()[0].body, "keep me");
        notes.delete(id).unwrap();
        notes.purge_deleted(now() + KEEP_DELETED + 1).unwrap();
        notes.restore(id).unwrap();
        assert!(notes.list().unwrap().is_empty());
    }

    #[test]
    fn recovers_a_damaged_database_from_its_backup() {
        let dir = temp_dir("corrupt");
        {
            let notes = Notes::open(&dir).unwrap();
            let id = notes.create().unwrap();
            notes.save(id, "precious", 0).unwrap();
            notes.back_up_if_due().unwrap();
        }
        std::fs::write(dir.join("notes.db"), vec![b'x'; 8192]).unwrap();
        let _ = std::fs::remove_file(dir.join("notes.db-wal"));
        let notes = Notes::open(&dir).unwrap();
        assert_eq!(notes.list().unwrap()[0].body, "precious");
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("notes.db.corrupt-"));
        assert!(kept, "the damaged file is set aside, not deleted");
    }

    #[test]
    fn leaves_data_from_a_newer_version_alone() {
        let dir = temp_dir("newer");
        {
            let notes = Notes::open(&dir).unwrap();
            notes.create().unwrap();
            notes.conn.execute_batch("PRAGMA user_version = 99").unwrap();
        }
        assert!(matches!(Notes::open(&dir), Err(crate::Error::TooNew)));
        assert!(dir.join("notes.db").exists());
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("private");
        let notes = Notes::open(&dir).unwrap();
        notes.create().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            assert_eq!(mode(&entry.path()), 0o600, "{:?}", entry.file_name());
        }
    }
}
