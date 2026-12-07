//! The open tabs and everything that happens to them: opening, closing, renaming, saving
//! and restoring. The editor keeps the active tab's live text in its native text control
//! and hands it back with [`Workspace::set_active_content`] before calling anything that
//! switches, closes or saves tabs.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::DocumentKind;
use crate::naming::{sanitized_file_name, unique_path};
use crate::session::{Session, SessionStore, TabRecord, modification_date, new_id};

/// What the workspace needs from the operating system. `Content` is a tab's text in
/// whatever form the native text control uses, formatting included.
pub trait Platform {
    type Content: Clone;

    /// An empty note.
    fn empty(&self) -> Self::Content;
    /// Monospaced content for Markdown source and code.
    fn code_content(&self, text: &str) -> Self::Content;
    fn plain_text(&self, content: &Self::Content) -> String;
    fn is_empty(&self, content: &Self::Content) -> bool;
    /// Whether the note uses anything a .txt file can't hold.
    fn has_formatting(&self, content: &Self::Content) -> bool;
    /// Lossless rich note format; platforms can use RTFD for embedded attachments.
    fn rich_text_extension(&self, _content: &Self::Content) -> &'static str {
        "rtf"
    }
    /// Whether saving as ordinary text would discard an attachment.
    fn has_attachments(&self, _content: &Self::Content) -> bool {
        false
    }
    /// Reads a note or source file; fails for anything that is not readable text.
    fn read_document(&self, path: &Path) -> io::Result<Self::Content>;
    /// Writes RTF for `.rtf` paths and plain text otherwise, atomically.
    fn write_document(&self, content: &Self::Content, path: &Path) -> io::Result<()>;
    /// A lossless copy for restoring the session.
    fn encode_snapshot(&self, content: &Self::Content) -> Option<Vec<u8>>;
    fn decode_snapshot(&self, data: &[u8]) -> Option<Self::Content>;
    /// Where untitled notes are saved.
    fn desktop_directory(&self) -> Option<PathBuf>;
    /// The local time as `yyyy-MM-dd_HH-mm`.
    fn timestamp_name(&self) -> String;
}

#[derive(Debug, Clone)]
pub struct Tab<C> {
    pub id: String,
    pub custom_title: Option<String>,
    pub content: C,
    pub file: Option<PathBuf>,
    /// Blankr created this file (an auto-saved note), so it may rename it or change its type.
    pub owns_file: bool,
    pub dirty: bool,
    pub kind: DocumentKind,
    /// Markdown and code open as viewers; this turns on editing (Markdown: shows the source).
    pub editing: bool,
    /// Prose wraps; code keeps its lines intact and scrolls sideways.
    pub wraps: bool,
}

impl<C> Tab<C> {
    fn new(content: C, kind: DocumentKind) -> Self {
        Tab {
            id: new_id(),
            custom_title: None,
            content,
            file: None,
            owns_file: false,
            dirty: false,
            kind,
            editing: false,
            wraps: kind == DocumentKind::Markdown,
        }
    }

    /// Whether the text can be typed into right now.
    pub fn editable(&self) -> bool {
        !self.kind.is_viewer() || self.editing
    }

    /// Whether the rendered Markdown is shown in place of the source.
    pub fn shows_preview(&self) -> bool {
        self.kind == DocumentKind::Markdown && !self.editing
    }

    pub fn title(&self) -> String {
        if let Some(t) = self.custom_title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            return t.to_owned();
        }
        if let Some(path) = &self.file {
            // Code and Markdown keep their extension: "main.py" says more than "main".
            let name = if self.kind.is_viewer() { path.file_name() } else { path.file_stem() };
            if let Some(name) = name {
                return name.to_string_lossy().into_owned();
            }
        }
        "Untitled".to_owned()
    }
}

/// A tab could not be written; it was left open so nothing is lost.
#[derive(Debug, PartialEq, Eq)]
pub struct SaveError {
    pub title: String,
}

pub struct Workspace<P: Platform> {
    pub platform: P,
    store: SessionStore,
    tabs: Vec<Tab<P::Content>>,
    selected: String,
}

fn is_rich_text(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtf") || e.eq_ignore_ascii_case("rtfd"))
}

/// Removes `.` and `..` so one file reached two ways is recognised as the same file.
pub fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl<P: Platform> Workspace<P> {
    /// Restores the previous session from `data_directory`, or starts with one empty note.
    pub fn open(platform: P, data_directory: PathBuf) -> Self {
        let store = SessionStore::new(data_directory);
        let (mut tabs, wanted) = match store.load() {
            Some(session) => (restore(&platform, &store, &session), session.selected_tab_id),
            None => (Vec::new(), None),
        };
        if tabs.is_empty() {
            tabs.push(Tab::new(platform.empty(), DocumentKind::Note));
        }
        let selected = tabs.iter().find(|t| Some(&t.id) == wanted.as_ref()).unwrap_or(&tabs[0]).id.clone();
        Workspace { platform, store, tabs, selected }
    }

    pub fn tabs(&self) -> &[Tab<P::Content>] {
        &self.tabs
    }

    pub fn selected_id(&self) -> &str {
        &self.selected
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_index(&self) -> usize {
        // The selection always names an open tab; fall back rather than panic.
        self.index_of(&self.selected).unwrap_or(0)
    }

    pub fn active(&self) -> &Tab<P::Content> {
        &self.tabs[self.active_index()]
    }

    fn active_mut(&mut self) -> &mut Tab<P::Content> {
        let i = self.active_index();
        &mut self.tabs[i]
    }

    // Editing

    /// Takes back the live text of the tab `id`, if it is still the active one.
    pub fn set_active_content(&mut self, id: &str, content: P::Content) {
        if self.selected == id {
            self.active_mut().content = content;
        }
    }

    /// Records an edit. Returns true the first time a tab becomes dirty.
    pub fn mark_edited(&mut self) -> bool {
        !std::mem::replace(&mut self.active_mut().dirty, true)
    }

    /// Returns false when nothing changed.
    pub fn set_editing(&mut self, editing: bool) -> bool {
        let tab = self.active_mut();
        if !tab.kind.is_viewer() || tab.editing == editing {
            return false;
        }
        tab.editing = editing;
        true
    }

    pub fn set_wraps(&mut self, wraps: bool) -> bool {
        let tab = self.active_mut();
        std::mem::replace(&mut tab.wraps, wraps) != wraps
    }

    // Titles

    /// The text while the title is being typed.
    pub fn set_title_draft(&mut self, id: &str, draft: &str) {
        if let Some(i) = self.index_of(id) {
            self.tabs[i].custom_title = (!draft.is_empty()).then(|| draft.to_owned());
        }
    }

    pub fn commit_title(&mut self, id: &str) {
        if let Some(i) = self.index_of(id) {
            let tab = &mut self.tabs[i];
            tab.custom_title = tab.custom_title.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
        }
    }

    // Tabs

    /// Returns false when `id` was already selected or is not open.
    pub fn select(&mut self, id: &str) -> bool {
        if self.selected == id || self.index_of(id).is_none() {
            return false;
        }
        self.selected = id.to_owned();
        true
    }

    pub fn add_tab(&mut self) {
        let tab = Tab::new(self.platform.empty(), DocumentKind::Note);
        self.selected = tab.id.clone();
        self.tabs.push(tab);
    }

    /// Saves and closes a tab; closing the last one leaves a fresh empty note.
    pub fn close(&mut self, id: &str) -> Result<(), SaveError> {
        let Some(i) = self.index_of(id) else { return Ok(()) };
        if !self.save_tab(i) {
            return Err(SaveError { title: self.tabs[i].title() });
        }
        let was_selected = self.selected == id;
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.add_tab();
        } else if was_selected {
            self.selected = self.tabs[i.saturating_sub(1)].id.clone();
        }
        Ok(())
    }

    /// Opens each file in its own tab. A file that is already open just gets selected, and
    /// an empty untitled tab is reused rather than left behind. Returns the files that
    /// could not be read.
    pub fn open_files(&mut self, paths: &[PathBuf]) -> Vec<PathBuf> {
        let mut failed = Vec::new();
        let mut last = None;
        for path in paths {
            let wanted = normalized(path);
            if let Some(tab) = self.tabs.iter().find(|t| t.file.as_deref().is_some_and(|f| normalized(f) == wanted)) {
                last = Some(tab.id.clone());
                continue;
            }
            let Ok(content) = self.platform.read_document(path) else {
                failed.push(path.clone());
                continue;
            };
            let tab = file_tab(&self.platform, path, content);
            last = Some(tab.id.clone());
            let i = self.active_index();
            let active = &self.tabs[i];
            if self.platform.is_empty(&active.content) && active.file.is_none() && active.custom_title.is_none() {
                self.selected = tab.id.clone();
                self.tabs[i] = tab;
            } else {
                self.tabs.push(tab);
            }
        }
        if let Some(id) = last {
            self.selected = id;
        }
        failed
    }

    // Saving

    /// Saves every tab to disk and records the open tabs so the next launch restores them.
    pub fn save_all_for_termination(&mut self) -> io::Result<()> {
        for i in 0..self.tabs.len() {
            self.save_tab(i);
        }
        self.save_session()
    }

    /// Cheap crash insurance: snapshots the session without touching the user's files.
    pub fn save_session(&self) -> io::Result<()> {
        let mut records = Vec::with_capacity(self.tabs.len());
        let mut failure = None;
        for tab in &self.tabs {
            if let Some(data) = self.platform.encode_snapshot(&tab.content)
                && let Err(e) = self.store.write_snapshot(&tab.id, &data)
            {
                failure = Some(e);
            }
            records.push(TabRecord {
                id: tab.id.clone(),
                custom_title: tab.custom_title.clone(),
                file_path: tab.file.as_ref().map(|f| f.to_string_lossy().into_owned()),
                owns_file: tab.owns_file,
                is_dirty: tab.dirty,
                file_modification_date: tab.file.as_deref().and_then(modification_date),
                is_editing: Some(tab.editing),
                wraps_lines: Some(tab.wraps),
            });
        }
        self.store.save(&Session { tabs: records, selected_tab_id: Some(self.selected.clone()) })?;
        failure.map_or(Ok(()), Err)
    }

    /// Writes a tab to disk. Returns false only when a write was needed and failed.
    fn save_tab(&mut self, i: usize) -> bool {
        let platform = &self.platform;
        let tab = &self.tabs[i];
        if platform.plain_text(&tab.content).trim().is_empty() && !platform.has_attachments(&tab.content) {
            return true;
        }
        let formatted = platform.has_formatting(&tab.content);
        let rich_extension = platform.rich_text_extension(&tab.content);
        let mut owns = tab.owns_file;
        let target = match &tab.file {
            Some(current) if tab.owns_file => {
                // Blankr named this file, so keep its name in step with the tab's title and
                // switch it to RTF once it carries formatting.
                let base = sanitized_file_name(tab.custom_title.as_deref())
                    .unwrap_or_else(|| current.file_stem().unwrap_or_default().to_string_lossy().into_owned());
                let ext = if current.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtfd")) {
                    "rtfd"
                } else if formatted || is_rich_text(current) {
                    rich_extension
                } else {
                    "txt"
                };
                let directory = current.parent().unwrap_or(Path::new("."));
                unique_path(directory, &base, ext, Some(current))
            }
            // A user-owned text/RTF file cannot hold attachments. Save a lossless
            // rich copy beside it and retain the original rather than dropping data.
            Some(current)
                if platform.has_attachments(&tab.content)
                    && !current.extension().is_some_and(|e| e.eq_ignore_ascii_case(rich_extension)) =>
            {
                owns = true;
                unique_path(
                    current.parent().unwrap_or(Path::new(".")),
                    &current.file_stem().unwrap_or_default().to_string_lossy(),
                    rich_extension,
                    None,
                )
            }
            Some(current) => current.clone(),
            None => {
                let Some(desktop) = platform.desktop_directory() else { return false };
                let base =
                    sanitized_file_name(tab.custom_title.as_deref()).unwrap_or_else(|| platform.timestamp_name());
                owns = true;
                unique_path(&desktop, &base, if formatted { rich_extension } else { "txt" }, None)
            }
        };
        if let Some(current) = &tab.file
            && !tab.dirty
            && normalized(current) == normalized(&target)
            && current.exists()
        {
            return true;
        }
        if platform.write_document(&tab.content, &target).is_err() {
            return false;
        }
        if let Some(old) = &tab.file
            && tab.owns_file
            && normalized(old) != normalized(&target)
        {
            let _ = std::fs::remove_file(old);
        }
        let tab = &mut self.tabs[i];
        tab.file = Some(target);
        tab.owns_file = owns;
        tab.dirty = false;
        true
    }
}

/// A tab for a file read from disk, styled for how it will be shown.
fn file_tab<P: Platform>(platform: &P, path: &Path, content: P::Content) -> Tab<P::Content> {
    let text = platform.plain_text(&content);
    let kind = DocumentKind::detect(Some(path), &text);
    let content = if kind.is_viewer() { platform.code_content(&text) } else { content };
    let mut tab = Tab::new(content, kind);
    tab.file = Some(path.to_owned());
    tab
}

fn restore<P: Platform>(platform: &P, store: &SessionStore, session: &Session) -> Vec<Tab<P::Content>> {
    let mut tabs = Vec::new();
    for record in &session.tabs {
        let snapshot = store.read_snapshot(&record.id).and_then(|d| platform.decode_snapshot(&d));
        let Some(path) = record.file_path.as_ref().map(PathBuf::from) else {
            let mut tab = Tab::new(snapshot.unwrap_or_else(|| platform.empty()), DocumentKind::Note);
            tab.id = record.id.clone();
            tab.custom_title = record.custom_title.clone();
            tab.dirty = record.is_dirty;
            tabs.push(tab);
            continue;
        };
        let unchanged = match (record.file_modification_date, modification_date(&path)) {
            (Some(recorded), Some(current)) => (current - recorded).abs() < 0.001,
            _ => false,
        };
        // Edits that never reached the file are brought back as their own note.
        let recovered = snapshot.clone().filter(|_| record.is_dirty);
        let content = match snapshot {
            Some(snapshot) if unchanged => Some((snapshot, record.is_dirty, None)),
            // The file was deleted or moved outside Blankr: respect that and drop the tab.
            _ if !path.exists() => None,
            _ => platform.read_document(&path).ok().map(|disk| (disk, false, recovered.clone())),
        };
        let (kept, lost) = match content {
            Some((content, dirty, lost)) => {
                let mut tab = file_tab(platform, &path, content);
                tab.id = record.id.clone();
                tab.custom_title = record.custom_title.clone();
                tab.owns_file = record.owns_file;
                tab.dirty = dirty;
                tab.editing = record.is_editing.unwrap_or(false);
                tab.wraps = record.wraps_lines.unwrap_or(tab.wraps);
                // Identical text means nothing was lost.
                let lost = lost.filter(|l| platform.plain_text(l) != platform.plain_text(&tab.content));
                (Some(tab), lost)
            }
            None => (None, recovered),
        };
        tabs.extend(kept);
        if let Some(lost) = lost {
            let mut tab = Tab::new(lost, DocumentKind::Note);
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            tab.custom_title = Some(format!("{name} (recovered)"));
            tab.dirty = true;
            tabs.push(tab);
        }
    }
    tabs
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub fn temp_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        // Beside the test program, in the build folder: nothing is left elsewhere.
        let scratch = std::env::current_exe().unwrap().with_file_name("scratch");
        let dir = scratch.join(format!("{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Text plus a flag standing in for formatting.
    #[derive(Clone, Debug, PartialEq)]
    struct Content(String, bool);

    struct Fake {
        desktop: PathBuf,
    }

    impl Platform for Fake {
        type Content = Content;
        fn empty(&self) -> Content {
            Content(String::new(), false)
        }
        fn code_content(&self, text: &str) -> Content {
            Content(text.into(), false)
        }
        fn plain_text(&self, c: &Content) -> String {
            c.0.clone()
        }
        fn is_empty(&self, c: &Content) -> bool {
            c.0.is_empty()
        }
        fn has_formatting(&self, c: &Content) -> bool {
            c.1
        }
        fn rich_text_extension(&self, c: &Content) -> &'static str {
            if c.0.contains('\u{fffc}') { "rtfd" } else { "rtf" }
        }
        fn has_attachments(&self, c: &Content) -> bool {
            c.0.contains('\u{fffc}')
        }
        fn read_document(&self, path: &Path) -> io::Result<Content> {
            let text = std::fs::read_to_string(path)?;
            Ok(Content(text, is_rich_text(path)))
        }
        fn write_document(&self, c: &Content, path: &Path) -> io::Result<()> {
            crate::session::atomic_write(path, c.0.as_bytes())
        }
        fn encode_snapshot(&self, c: &Content) -> Option<Vec<u8>> {
            Some(format!("{}{}", u8::from(c.1), c.0).into_bytes())
        }
        fn decode_snapshot(&self, data: &[u8]) -> Option<Content> {
            let s = std::str::from_utf8(data).ok()?;
            Some(Content(s.get(1..)?.into(), s.starts_with('1')))
        }
        fn desktop_directory(&self) -> Option<PathBuf> {
            self.desktop.is_dir().then(|| self.desktop.clone())
        }
        fn timestamp_name(&self) -> String {
            "2026-01-02_03-04".into()
        }
    }

    struct Env {
        root: PathBuf,
    }

    impl Env {
        fn new(name: &str) -> Env {
            let root = temp_dir(name);
            std::fs::create_dir_all(root.join("Desktop")).unwrap();
            Env { root }
        }
        fn open(&self) -> Workspace<Fake> {
            Workspace::open(Fake { desktop: self.root.join("Desktop") }, self.root.join("data"))
        }
        fn desktop(&self, name: &str) -> PathBuf {
            self.root.join("Desktop").join(name)
        }
        fn file(&self, name: &str, text: &str) -> PathBuf {
            let p = self.root.join(name);
            std::fs::write(&p, text).unwrap();
            p
        }
    }

    fn type_text(ws: &mut Workspace<Fake>, text: &str, formatted: bool) {
        let id = ws.selected_id().to_owned();
        ws.set_active_content(&id, Content(text.into(), formatted));
        ws.mark_edited();
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn starts_with_one_blank_note_and_never_saves_blank_ones() {
        let env = Env::new("blank");
        let mut ws = env.open();
        assert_eq!(ws.tabs().len(), 1);
        assert_eq!(ws.active().title(), "Untitled");
        type_text(&mut ws, "  \n ", false);
        ws.save_all_for_termination().unwrap();
        assert_eq!(std::fs::read_dir(env.root.join("Desktop")).unwrap().count(), 0);
    }

    #[test]
    fn autosaves_untitled_notes_and_follows_title_and_format() {
        let env = Env::new("autosave");
        let mut ws = env.open();
        type_text(&mut ws, "hello", false);
        ws.save_all_for_termination().unwrap();
        let first = env.desktop("2026-01-02_03-04.txt");
        assert_eq!(read(&first), "hello");
        assert!(ws.active().owns_file);

        // Renaming moves the file; formatting turns it into RTF.
        let id = ws.selected_id().to_owned();
        ws.set_title_draft(&id, "  My Plan ");
        ws.commit_title(&id);
        type_text(&mut ws, "hello!", true);
        ws.save_all_for_termination().unwrap();
        assert!(!first.exists());
        assert_eq!(read(&env.desktop("My Plan.rtf")), "hello!");

        // Once RTF it stays RTF.
        type_text(&mut ws, "plain again", false);
        ws.save_all_for_termination().unwrap();
        assert_eq!(read(&env.desktop("My Plan.rtf")), "plain again");
        assert_eq!(std::fs::read_dir(env.root.join("Desktop")).unwrap().count(), 1);
    }

    #[test]
    fn attachments_promote_notes_to_a_lossless_format_without_removing_user_files() {
        let env = Env::new("attachment-format");
        let mut ws = env.open();
        type_text(&mut ws, "\u{fffc}", true);
        ws.save_all_for_termination().unwrap();
        let first = env.desktop("2026-01-02_03-04.rtfd");
        assert_eq!(ws.active().file.as_deref(), Some(first.as_path()));
        assert_eq!(read(&first), "\u{fffc}");
        type_text(&mut ws, "attachment removed", false);
        ws.save_all_for_termination().unwrap();
        assert_eq!(ws.active().file.as_deref(), Some(first.as_path()));

        let original = env.file("Original.rtf", "original content");
        let collision = env.file("Original.rtfd", "another note");
        ws.open_files(std::slice::from_ref(&original));
        type_text(&mut ws, "attached \u{fffc}", true);
        ws.save_all_for_termination().unwrap();
        assert_eq!(read(&original), "original content");
        assert_eq!(read(&collision), "another note");
        assert_eq!(read(&env.root.join("Original 2.rtfd")), "attached \u{fffc}");
        assert!(ws.active().owns_file);
    }

    #[test]
    fn never_overwrites_another_file() {
        let env = Env::new("nooverwrite");
        std::fs::write(env.desktop("Ideas.txt"), "mine").unwrap();
        let mut ws = env.open();
        let id = ws.selected_id().to_owned();
        ws.set_title_draft(&id, "Ideas");
        type_text(&mut ws, "new", false);
        ws.save_all_for_termination().unwrap();
        assert_eq!(read(&env.desktop("Ideas.txt")), "mine");
        assert_eq!(read(&env.desktop("Ideas 2.txt")), "new");
    }

    #[test]
    fn saves_opened_files_in_place_only_when_changed() {
        let env = Env::new("inplace");
        let path = env.file("a.py", "print(1)\n");
        let mut ws = env.open();
        assert!(ws.open_files(std::slice::from_ref(&path)).is_empty());
        assert_eq!(ws.tabs().len(), 1, "the blank tab is reused");
        assert_eq!(ws.active().kind, DocumentKind::Code("python"));
        assert_eq!(ws.active().title(), "a.py");
        assert!(!ws.active().editable());

        std::fs::write(&path, "changed elsewhere").unwrap();
        ws.save_all_for_termination().unwrap();
        assert_eq!(read(&path), "changed elsewhere", "a clean tab never overwrites");

        // Retitling a file Blankr does not own never renames it.
        let id = ws.selected_id().to_owned();
        ws.set_title_draft(&id, "Other");
        assert!(ws.set_editing(true));
        type_text(&mut ws, "print(2)\n", false);
        ws.save_all_for_termination().unwrap();
        assert_eq!(read(&path), "print(2)\n");
    }

    #[test]
    fn opening_dedupes_and_reports_failures() {
        let env = Env::new("open");
        let a = env.file("a.txt", "a");
        let b = env.file("b.md", "# b");
        let mut ws = env.open();
        let failed = ws.open_files(&[a.clone(), b.clone(), env.root.join("missing.txt")]);
        assert_eq!(failed, vec![env.root.join("missing.txt")]);
        assert_eq!(ws.tabs().len(), 2);
        assert!(ws.active().shows_preview());
        assert!(ws.open_files(&[env.root.join("./a.txt")]).is_empty());
        assert_eq!(ws.tabs().len(), 2);
        assert_eq!(ws.active().file.as_ref(), Some(&a));
    }

    #[test]
    fn closing_saves_selects_the_previous_tab_and_keeps_one() {
        let env = Env::new("close");
        let mut ws = env.open();
        let first = ws.selected_id().to_owned();
        ws.add_tab();
        type_text(&mut ws, "two", false);
        let second = ws.selected_id().to_owned();
        ws.add_tab();
        assert!(ws.select(&second));
        ws.close(&second).unwrap();
        assert_eq!(ws.selected_id(), first);
        assert_eq!(read(&env.desktop("2026-01-02_03-04.txt")), "two");
        ws.close(&first).unwrap();
        let last = ws.selected_id().to_owned();
        ws.close(&last).unwrap();
        assert_eq!(ws.tabs().len(), 1);
        assert_ne!(ws.selected_id(), last);
    }

    #[test]
    fn keeps_a_tab_that_cannot_be_saved() {
        let env = Env::new("fail");
        std::fs::remove_dir_all(env.root.join("Desktop")).unwrap();
        let mut ws = env.open();
        type_text(&mut ws, "precious", false);
        let id = ws.selected_id().to_owned();
        assert_eq!(ws.close(&id), Err(SaveError { title: "Untitled".into() }));
        assert_eq!(ws.tabs().len(), 1);
        // Quitting anyway still keeps it for the next launch.
        ws.save_all_for_termination().unwrap();
        let again = env.open();
        assert_eq!(again.active().content.0, "precious");
        assert!(again.active().dirty);
    }

    #[test]
    fn restores_tabs_selection_modes_and_formatting() {
        let env = Env::new("restore");
        let md = env.file("a.md", "# a");
        let mut ws = env.open();
        type_text(&mut ws, "note", true);
        ws.add_tab();
        ws.open_files(std::slice::from_ref(&md));
        ws.set_editing(true);
        ws.set_wraps(false);
        let selected = ws.selected_id().to_owned();
        let untitled = ws.tabs()[0].id.clone();
        ws.save_session().unwrap();

        let again = env.open();
        assert_eq!(again.tabs().len(), 2);
        assert_eq!(again.selected_id(), selected);
        assert!(again.active().editing && !again.active().wraps);
        assert_eq!(again.tabs()[0].id, untitled);
        assert_eq!(again.tabs()[0].content, Content("note".into(), true));
        assert!(again.tabs()[0].dirty);
    }

    #[test]
    fn prefers_the_file_when_it_changed_but_keeps_unsaved_edits() {
        let env = Env::new("changed");
        let path = env.file("a.txt", "one");
        let mut ws = env.open();
        ws.open_files(std::slice::from_ref(&path));
        type_text(&mut ws, "unsaved", false);
        ws.save_session().unwrap();
        // Same modification date: the snapshot wins.
        assert_eq!(env.open().active().content.0, "unsaved");

        std::fs::write(&path, "two").unwrap();
        // Later by more than a second, the finest step some disks record.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        let again = env.open();
        assert_eq!(again.tabs().len(), 2);
        assert_eq!(again.tabs()[0].content.0, "two");
        assert_eq!(again.tabs()[1].content.0, "unsaved");
        assert_eq!(again.tabs()[1].title(), "a (recovered)");
    }

    #[test]
    fn drops_tabs_of_deleted_files_unless_they_hold_unsaved_edits() {
        let env = Env::new("deleted");
        let clean = env.file("clean.txt", "c");
        let dirty = env.file("dirty.txt", "d");
        let mut ws = env.open();
        ws.open_files(&[clean.clone(), dirty.clone()]);
        type_text(&mut ws, "d plus", false);
        ws.save_session().unwrap();
        std::fs::remove_file(clean).unwrap();
        std::fs::remove_file(dirty).unwrap();
        let again = env.open();
        assert_eq!(again.tabs().len(), 1);
        assert_eq!(again.active().content.0, "d plus");
        assert!(again.active().file.is_none());
    }
}
