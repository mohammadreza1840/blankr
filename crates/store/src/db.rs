//! Opening a database safely: private to the user, checked, and never silently lost.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::{Error, Result, now};

pub(crate) struct Schema {
    pub version: i64,
    /// Brings an empty or older database up to `version`.
    pub sql: &'static str,
    /// Notes wait for the disk on every save; clipboard history favors speed.
    pub durable: bool,
}

/// A folder only this user can look into.
pub(crate) fn private_directory(directory: &Path) -> Result<()> {
    std::fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn restrict(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    let _ = path;
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn connect(path: &Path, schema: &Schema) -> Result<Connection> {
    // Create the file first so it is never readable by others, even briefly.
    std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    restrict(path)?;
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(Error::Database(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
            Some(check),
        )));
    }
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > schema.version {
        return Err(Error::TooNew);
    }
    // `journal_mode` answers with a row, so it cannot go through `execute`.
    conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    conn.execute_batch(if schema.durable {
        "PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON;"
    } else {
        "PRAGMA synchronous = NORMAL;"
    })?;
    // Deleted text is overwritten rather than left in free pages.
    conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON;")?;
    if version < schema.version {
        conn.execute_batch(&format!("BEGIN; {} PRAGMA user_version = {}; COMMIT;", schema.sql, schema.version))?;
    }
    Ok(conn)
}

fn is_damage(error: &Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(error, Error::Database(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code, DatabaseCorrupt | NotADatabase))
}

/// Opens `path`. A damaged file is set aside (never deleted) and replaced by `backup`
/// when there is one, otherwise by an empty database.
pub(crate) fn open(path: &Path, schema: &Schema, backup: Option<&Path>) -> Result<Connection> {
    if let Some(directory) = path.parent() {
        private_directory(directory)?;
    }
    match connect(path, schema) {
        Err(error) if is_damage(&error) => {
            let aside = format!(".corrupt-{}", now());
            for suffix in ["", "-wal", "-shm"] {
                let file = with_suffix(path, suffix);
                if file.exists() {
                    std::fs::rename(&file, with_suffix(path, &format!("{aside}{suffix}")))?;
                }
            }
            if let Some(backup) = backup.filter(|b| b.exists()) {
                std::fs::copy(backup, path)?;
                if let Ok(conn) = connect(path, schema) {
                    return Ok(conn);
                }
                std::fs::remove_file(path)?;
            }
            connect(path, schema)
        }
        other => other,
    }
}

/// Writes a compact copy of the database to `to`, replacing it only once complete.
pub(crate) fn back_up(conn: &Connection, to: &Path) -> Result<()> {
    let partial = with_suffix(to, ".partial");
    let _ = std::fs::remove_file(&partial);
    conn.execute("VACUUM INTO ?1", [partial.to_string_lossy()])?;
    restrict(&partial)?;
    std::fs::rename(partial, to)?;
    Ok(())
}
