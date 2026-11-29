//! Clipboard history. Copying the same thing again moves it up instead of duplicating it;
//! pinned entries are exempt from every limit.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::db::{self, Schema};
use crate::settings::Sort;
use crate::{Result, Settings};

const SCHEMA: Schema = Schema {
    version: 1,
    sql: "CREATE TABLE IF NOT EXISTS items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            hash BLOB NOT NULL UNIQUE,
            kind INTEGER NOT NULL,
            title TEXT NOT NULL,
            text TEXT NOT NULL,
            app_id TEXT,
            app_name TEXT,
            first_copied INTEGER NOT NULL,
            last_copied INTEGER NOT NULL,
            copies INTEGER NOT NULL DEFAULT 1,
            pin TEXT UNIQUE,
            bytes INTEGER NOT NULL,
            thumb BLOB
          );
          CREATE TABLE IF NOT EXISTS contents (
            item_id INTEGER NOT NULL REFERENCES items (id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            type TEXT NOT NULL,
            data BLOB NOT NULL
          );
          CREATE INDEX IF NOT EXISTS contents_item ON contents (item_id);",
    durable: false,
};

/// Larger copies are not kept.
pub const MAX_ITEM_BYTES: usize = 20_000_000;
const MAX_TITLE_CHARS: usize = 500;
const MAX_SEARCH_CHARS: usize = 20_000;
/// Letters offered as pin shortcuts. Those used by editing commands and "new note" are
/// left out.
const PIN_LETTERS: &str = "bdefghijklmorstuy";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Image,
    Files,
}

impl Kind {
    fn code(self) -> i64 {
        match self {
            Kind::Text => 0,
            Kind::Image => 1,
            Kind::Files => 2,
        }
    }

    fn from_code(code: i64) -> Kind {
        match code {
            1 => Kind::Image,
            2 => Kind::Files,
            _ => Kind::Text,
        }
    }
}

/// One thing taken from the system clipboard.
#[derive(Debug, Clone)]
pub struct Clip {
    pub kind: Kind,
    /// Every representation worth putting back: (platform type name, bytes). The one that
    /// identifies the content comes first.
    pub contents: Vec<(String, Vec<u8>)>,
    /// The plain text, a file list, or a description of an image. Used to show and search.
    pub text: String,
    pub app_id: Option<String>,
    pub app_name: Option<String>,
    /// A small PNG (or platform bitmap) preview for images.
    pub thumb: Option<Vec<u8>>,
}

/// A stored entry without its contents.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: i64,
    pub kind: Kind,
    /// The first line or so, for the list.
    pub title: String,
    /// Searchable text.
    pub text: String,
    pub app_id: Option<String>,
    pub app_name: Option<String>,
    pub first_copied: i64,
    pub last_copied: i64,
    pub copies: i64,
    /// A pinned entry's shortcut letter.
    pub pin: Option<char>,
    pub bytes: i64,
}

fn prefix(text: &str, characters: usize) -> &str {
    text.char_indices().nth(characters).map_or(text, |(i, _)| &text[..i])
}

/// The list shows one line, with runs of whitespace folded.
fn title_of(text: &str) -> String {
    let mut out = String::new();
    for word in prefix(text.trim_start(), MAX_TITLE_CHARS * 2).split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    prefix(&out, MAX_TITLE_CHARS).to_owned()
}

/// 128-bit FNV-1a over the identifying representation, so equal copies collapse into one.
fn hash(clip: &Clip) -> [u8; 16] {
    const PRIME: u128 = 0x0000000001000000000000000000013B;
    let mut h: u128 = 0x6C62272E07BB014262B821756295C58D;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u128::from(b)).wrapping_mul(PRIME);
        }
    };
    feed(&[clip.kind.code() as u8]);
    match clip.kind {
        // Text is the same whichever formats came with it, and a file list is its paths.
        Kind::Text | Kind::Files => feed(clip.text.as_bytes()),
        _ => {
            if let Some((_, data)) = clip.contents.first() {
                feed(data);
            }
        }
    }
    h.to_le_bytes()
}

pub struct Clipboard {
    conn: Connection,
}

impl Clipboard {
    pub fn open(directory: &Path) -> Result<Clipboard> {
        Ok(Clipboard { conn: db::open(&directory.join("clipboard.db"), &SCHEMA, None)? })
    }

    /// Records a copy. Returns `None` when it is empty or too large to keep.
    pub fn add(&mut self, clip: &Clip, at: i64) -> Result<Option<i64>> {
        let bytes: usize = clip.contents.iter().map(|(_, d)| d.len()).sum();
        if bytes == 0 || bytes > MAX_ITEM_BYTES || (clip.kind == Kind::Text && clip.text.trim().is_empty()) {
            return Ok(None);
        }
        let hash = hash(clip);
        let tx = self.conn.transaction()?;
        let existing: Option<i64> =
            tx.query_row("SELECT id FROM items WHERE hash = ?1", [&hash[..]], |r| r.get(0)).optional()?;
        let id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE items SET last_copied = ?2, copies = copies + 1, app_id = COALESCE(?3, app_id),
                     app_name = COALESCE(?4, app_name), bytes = ?5 WHERE id = ?1",
                    params![id, at, clip.app_id, clip.app_name, bytes as i64],
                )?;
                tx.execute("DELETE FROM contents WHERE item_id = ?1", [id])?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO items (hash, kind, title, text, app_id, app_name, first_copied, last_copied, bytes, thumb)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9)",
                    params![
                        &hash[..],
                        clip.kind.code(),
                        title_of(&clip.text),
                        prefix(&clip.text, MAX_SEARCH_CHARS),
                        clip.app_id,
                        clip.app_name,
                        at,
                        bytes as i64,
                        clip.thumb
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        {
            let mut insert =
                tx.prepare("INSERT INTO contents (item_id, position, type, data) VALUES (?1, ?2, ?3, ?4)")?;
            for (position, (kind, data)) in clip.contents.iter().enumerate() {
                insert.execute(params![id, position as i64, kind, data])?;
            }
        }
        tx.commit()?;
        Ok(Some(id))
    }

    /// Entries as the list shows them: pinned first, then in the chosen order.
    pub fn list(&self, sort: Sort) -> Result<Vec<Item>> {
        let order = match sort {
            Sort::LastCopied => "last_copied DESC",
            Sort::FirstCopied => "first_copied DESC",
            Sort::MostCopied => "copies DESC, last_copied DESC",
        };
        let mut statement = self.conn.prepare(&format!(
            "SELECT id, kind, title, text, app_id, app_name, first_copied, last_copied, copies, pin, bytes
             FROM items ORDER BY pin IS NULL, pin, {order}, id DESC"
        ))?;
        let rows = statement.query_map([], |r| {
            Ok(Item {
                id: r.get(0)?,
                kind: Kind::from_code(r.get(1)?),
                title: r.get(2)?,
                text: r.get(3)?,
                app_id: r.get(4)?,
                app_name: r.get(5)?,
                first_copied: r.get(6)?,
                last_copied: r.get(7)?,
                copies: r.get(8)?,
                pin: r.get::<_, Option<String>>(9)?.and_then(|p| p.chars().next()),
                bytes: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Everything needed to put an entry back on the clipboard.
    pub fn contents(&self, id: i64) -> Result<Vec<(String, Vec<u8>)>> {
        let mut statement =
            self.conn.prepare("SELECT type, data FROM contents WHERE item_id = ?1 ORDER BY position")?;
        let rows = statement.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn thumbnail(&self, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self.conn.query_row("SELECT thumb FROM items WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    /// Moves an entry to the top after it is copied again from the list.
    pub fn touch(&self, id: i64, at: i64) -> Result<()> {
        self.conn
            .execute("UPDATE items SET last_copied = ?2, copies = copies + 1 WHERE id = ?1", params![id, at])?;
        Ok(())
    }

    /// Pins (taking a free shortcut letter) or unpins. Returns false when all letters are taken.
    pub fn set_pinned(&self, id: i64, pinned: bool) -> Result<bool> {
        if !pinned {
            self.conn.execute("UPDATE items SET pin = NULL WHERE id = ?1", [id])?;
            return Ok(true);
        }
        let mut statement = self.conn.prepare("SELECT pin FROM items WHERE pin IS NOT NULL")?;
        let taken: String = statement.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?;
        let Some(letter) = PIN_LETTERS.chars().find(|&c| !taken.contains(c)) else { return Ok(false) };
        self.conn
            .execute("UPDATE items SET pin = ?2 WHERE id = ?1 AND pin IS NULL", params![id, letter.to_string()])?;
        Ok(true)
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM items WHERE id = ?1", [id])?;
        self.scrub()
    }

    /// Removes the history; pinned entries stay unless `everything` is set.
    pub fn clear(&self, everything: bool) -> Result<()> {
        self.conn.execute("DELETE FROM items WHERE ?1 OR pin IS NULL", [everything])?;
        if everything {
            self.conn.execute_batch("VACUUM")?;
        }
        self.scrub()
    }

    /// Applies the history size and age limits.
    pub fn trim(&self, settings: &Settings, at: i64) -> Result<usize> {
        let mut removed = 0;
        if settings.keep_days > 0 {
            let oldest = at - i64::from(settings.keep_days) * 86_400;
            removed += self.conn.execute("DELETE FROM items WHERE pin IS NULL AND last_copied < ?1", [oldest])?;
        }
        removed += self.conn.execute(
            "DELETE FROM items WHERE id IN (
               SELECT id FROM items WHERE pin IS NULL ORDER BY last_copied DESC, id DESC LIMIT -1 OFFSET ?1)",
            [settings.max_items],
        )?;
        if removed > 0 {
            self.scrub()?;
        }
        Ok(removed)
    }

    /// Folds the write-ahead log back in, so deleted entries do not linger in it.
    fn scrub(&self) -> Result<()> {
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_dir;

    fn text(s: &str) -> Clip {
        Clip {
            kind: Kind::Text,
            contents: vec![("public.utf8-plain-text".into(), s.as_bytes().to_vec())],
            text: s.into(),
            app_id: Some("com.example".into()),
            app_name: Some("Example".into()),
            thumb: None,
        }
    }

    fn titles(c: &Clipboard, sort: Sort) -> Vec<String> {
        c.list(sort).unwrap().into_iter().map(|i| i.title).collect()
    }

    #[test]
    fn stores_orders_and_merges_repeats() {
        let dir = temp_dir("clip");
        let mut c = Clipboard::open(&dir).unwrap();
        let a = c.add(&text("one\n\n two"), 10).unwrap().unwrap();
        c.add(&text("three"), 20).unwrap();
        let mut again = text("one\n\n two");
        again.contents.push(("public.html".into(), b"<b>".to_vec()));
        again.app_id = None;
        assert_eq!(c.add(&again, 30).unwrap(), Some(a));
        assert_eq!(titles(&c, Sort::LastCopied), ["one two", "three"]);
        assert_eq!(titles(&c, Sort::FirstCopied), ["three", "one two"]);
        assert_eq!(titles(&c, Sort::MostCopied), ["one two", "three"]);
        let item = &c.list(Sort::LastCopied).unwrap()[0];
        assert_eq!((item.copies, item.app_id.as_deref()), (2, Some("com.example")));
        assert_eq!(c.contents(a).unwrap().len(), 2, "the newest representations win");
        drop(c);
        assert_eq!(Clipboard::open(&dir).unwrap().list(Sort::LastCopied).unwrap().len(), 2);
    }

    #[test]
    fn tells_file_selections_apart() {
        let mut c = Clipboard::open(&temp_dir("files")).unwrap();
        let files = |paths: &str| Clip { kind: Kind::Files, ..text(paths) };
        let one = c.add(&files("/a"), 1).unwrap();
        let mut two = files("/a\n/b");
        two.contents = files("/a").contents;
        assert_ne!(c.add(&two, 2).unwrap(), one, "same first file, different selection");
    }

    #[test]
    fn ignores_empty_and_oversized_copies() {
        let mut c = Clipboard::open(&temp_dir("limits")).unwrap();
        assert_eq!(c.add(&text("  \n"), 1).unwrap(), None);
        assert_eq!(c.add(&text(&"a".repeat(MAX_ITEM_BYTES + 1)), 1).unwrap(), None);
        let long = "é ".repeat(40_000);
        c.add(&text(&long), 1).unwrap().unwrap();
        let item = &c.list(Sort::LastCopied).unwrap()[0];
        assert_eq!(item.title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(item.text.chars().count(), MAX_SEARCH_CHARS);
        assert_eq!(c.contents(item.id).unwrap()[0].1.len(), long.len(), "the full copy is kept");
    }

    #[test]
    fn trims_by_count_and_age_but_never_pins() {
        let mut c = Clipboard::open(&temp_dir("trim")).unwrap();
        let day = 86_400;
        let old = c.add(&text("pinned old"), 0).unwrap().unwrap();
        assert!(c.set_pinned(old, true).unwrap());
        for i in 1..=5 {
            c.add(&text(&format!("n{i}")), i * day).unwrap();
        }
        let settings = Settings { max_items: 3, ..Settings::default() };
        assert_eq!(c.trim(&settings, 5 * day).unwrap(), 2);
        assert_eq!(titles(&c, Sort::LastCopied), ["pinned old", "n5", "n4", "n3"]);
        c.trim(&Settings { keep_days: 1, ..settings }, 5 * day + 1).unwrap();
        assert_eq!(titles(&c, Sort::LastCopied), ["pinned old", "n5"]);
    }

    #[test]
    fn pins_with_letters_and_clears() {
        let mut c = Clipboard::open(&temp_dir("pins")).unwrap();
        let ids: Vec<i64> = (0..22).map(|i| c.add(&text(&format!("p{i}")), i).unwrap().unwrap()).collect();
        for (n, id) in ids.iter().enumerate() {
            assert_eq!(c.set_pinned(*id, true).unwrap(), n < PIN_LETTERS.len());
        }
        assert_eq!(c.list(Sort::LastCopied).unwrap()[0].pin, Some('b'));
        c.set_pinned(ids[0], false).unwrap();
        assert!(c.set_pinned(ids[21], true).unwrap());
        assert_eq!(c.list(Sort::LastCopied).unwrap().iter().find(|i| i.id == ids[21]).unwrap().pin, Some('b'));
        c.clear(false).unwrap();
        assert_eq!(c.list(Sort::LastCopied).unwrap().len(), PIN_LETTERS.len());
        c.clear(true).unwrap();
        assert!(c.list(Sort::LastCopied).unwrap().is_empty());
    }

    #[test]
    fn deleted_text_leaves_no_trace_on_disk() {
        let dir = temp_dir("scrub");
        let mut c = Clipboard::open(&dir).unwrap();
        let marker = "UNIQUE-MARKER-7f3a9c";
        let id = c.add(&text(marker), 1).unwrap().unwrap();
        c.delete(id).unwrap();
        assert!(c.contents(id).unwrap().is_empty());
        drop(c);
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let data = std::fs::read(entry.path()).unwrap();
            assert!(!data.windows(marker.len()).any(|w| w == marker.as_bytes()), "{:?}", entry.file_name());
        }
    }

    #[test]
    fn starts_over_when_damaged() {
        let dir = temp_dir("clip-corrupt");
        drop(Clipboard::open(&dir).unwrap());
        std::fs::write(dir.join("clipboard.db"), vec![b'z'; 4096]).unwrap();
        assert!(Clipboard::open(&dir).unwrap().list(Sort::LastCopied).unwrap().is_empty());
    }
}
