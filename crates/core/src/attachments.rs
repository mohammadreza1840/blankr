//! Managed copies of note attachments. A note links to the copy, so moving or
//! deleting the original file does not break the attachment.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::session::new_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// Absolute path to the managed copy.
    pub path: PathBuf,
    /// Original file name, for the attachment label.
    pub name: String,
    pub size: u64,
}

impl Attachment {
    /// A local file URL suitable for a note hyperlink, including spaces and Unicode.
    pub fn file_url(&self) -> String {
        file_url(&self.path)
    }
}

#[derive(Debug, Clone)]
pub struct AttachmentStore {
    directory: PathBuf,
}

impl AttachmentStore {
    /// `data_directory` is the app's existing support-data directory.
    pub fn new(data_directory: impl Into<PathBuf>) -> Self {
        Self { directory: data_directory.into().join("Attachments") }
    }

    /// Copies one regular file without reading it all into memory. Each import has
    /// its own directory, so equal file names never overwrite an earlier attachment.
    pub fn import(&self, source: &Path) -> io::Result<Attachment> {
        let name = source.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
        let mut input = File::open(source)?;
        if !input.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "attachment is not a regular file"));
        }
        fs::create_dir_all(&self.directory)?;
        let root = fs::canonicalize(&self.directory)?;
        let directory = loop {
            let directory = root.join(new_id());
            match fs::create_dir(&directory) {
                Ok(()) => break directory,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let path = directory.join(name);
        let temporary = directory.join(if name == "~blankr-import.partial" {
            "~blankr-import-2.partial"
        } else {
            "~blankr-import.partial"
        });
        let copied = (|| {
            let mut output = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
            let size = io::copy(&mut input, &mut output)?;
            output.sync_all()?;
            drop(output);
            fs::rename(&temporary, &path)?;
            Ok(Attachment { path, name: name.to_string_lossy().into_owned(), size })
        })();
        if copied.is_err() {
            // Only this import's temporary file and new, otherwise empty directory.
            let _ = fs::remove_file(&temporary);
            let _ = fs::remove_dir(&directory);
        }
        copied
    }
}

fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy();
    // Windows canonical paths use a verbatim prefix, which is not part of a URL.
    let text = if cfg!(windows) {
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            format!("//{}", unc.replace('\\', "/"))
        } else {
            text.strip_prefix(r"\\?\").unwrap_or(&text).replace('\\', "/")
        }
    } else {
        text.into_owned()
    };
    let prefix = if text.starts_with("//") {
        "file:"
    } else if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    };
    let mut url = String::from(prefix);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            url.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(url, "%{byte:02X}");
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::temp_dir;

    #[test]
    fn copied_attachment_survives_original_deletion() {
        let directory = temp_dir("attachments-copy");
        let original = directory.join("report.pdf");
        fs::write(&original, b"attachment contents").unwrap();
        let store = AttachmentStore::new(directory.join("data"));
        let attachment = store.import(&original).unwrap();
        fs::remove_file(original).unwrap();
        assert_eq!(attachment.name, "report.pdf");
        assert_eq!(attachment.size, 19);
        assert!(attachment.path.is_absolute());
        assert_eq!(fs::read(&attachment.path).unwrap(), b"attachment contents");
        assert_eq!(fs::read_dir(attachment.path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn equal_names_get_independent_copies() {
        let directory = temp_dir("attachments-distinct");
        let original = directory.join("report.txt");
        let store = AttachmentStore::new(directory.join("data"));
        fs::write(&original, b"first").unwrap();
        let first = store.import(&original).unwrap();
        fs::write(&original, b"second").unwrap();
        let second = store.import(&original).unwrap();
        assert_ne!(first.path, second.path);
        assert_eq!(fs::read(first.path).unwrap(), b"first");
        assert_eq!(fs::read(second.path).unwrap(), b"second");
    }

    #[test]
    fn preserves_unicode_names_and_encodes_local_urls() {
        let directory = temp_dir("attachments-unicode");
        let name = "گزارش فارسی #1.pdf";
        let original = directory.join(name);
        fs::write(&original, b"pdf").unwrap();
        let attachment = AttachmentStore::new(directory.join("data")).import(&original).unwrap();
        assert_eq!(attachment.name, name);
        assert_eq!(attachment.path.file_name().unwrap(), name);
        let url = attachment.file_url();
        assert!(url.starts_with("file:///"), "{url}");
        assert!(url.ends_with("%20%231.pdf"), "{url}");
        assert!(!url.contains([' ', '#', '\\']));
    }

    #[test]
    fn rejects_missing_files_and_directories_without_partial_imports() {
        let directory = temp_dir("attachments-invalid");
        let store = AttachmentStore::new(directory.join("data"));
        assert!(store.import(&directory.join("missing.txt")).is_err());
        assert!(store.import(&directory).is_err());
        assert!(!directory.join("data").exists());
    }
}
