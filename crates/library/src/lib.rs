//! Capture library: every capture is auto-saved as a `.snapcraft` file in
//! the library folder, with a small JSON index for fast listing/search.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use snapcraft_doc::Document;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Doc(#[from] snapcraft_io::IoError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, LibraryError>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// File name inside the library folder.
    pub file: String,
    pub created: DateTime<Local>,
    pub modified: DateTime<Local>,
    pub width: u32,
    pub height: u32,
    pub source: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

pub struct Library {
    dir: PathBuf,
    entries: Vec<Entry>,
}

const INDEX: &str = "index.json";

impl Library {
    /// Open (creating if needed) the library at `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        let mut entries: Vec<Entry> = std::fs::read(dir.join(INDEX))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Drop index rows whose file vanished.
        entries.retain(|e| dir.join(&e.file).exists());
        Ok(Self { dir, entries })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Entries, newest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn path_of(&self, e: &Entry) -> PathBuf {
        self.dir.join(&e.file)
    }

    fn write_index(&self) -> Result<()> {
        let tmp = self.dir.join("index.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.entries)?)?;
        std::fs::rename(tmp, self.dir.join(INDEX))?;
        Ok(())
    }

    /// Store a new capture; returns its path.
    pub fn add(&mut self, doc: &Document) -> Result<PathBuf> {
        let now = Local::now();
        let stem = now.format("%Y-%m-%d %H.%M.%S").to_string();
        let mut file = format!("{stem}.{}", snapcraft_io::EXTENSION);
        let mut n = 1;
        while self.dir.join(&file).exists() {
            n += 1;
            file = format!("{stem} ({n}).{}", snapcraft_io::EXTENSION);
        }
        let path = self.dir.join(&file);
        snapcraft_io::save(doc, &path)?;
        self.entries.insert(
            0,
            Entry {
                file,
                created: now,
                modified: now,
                width: doc.width(),
                height: doc.height(),
                source: doc.meta.source.clone(),
                tags: doc.meta.tags.clone(),
            },
        );
        self.write_index()?;
        Ok(path)
    }

    /// Save changes to an existing library document.
    pub fn update(&mut self, path: &Path, doc: &Document) -> Result<()> {
        snapcraft_io::save(doc, path)?;
        if let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| self.dir.join(&e.file) == path)
        {
            e.modified = Local::now();
            e.width = doc.width();
            e.height = doc.height();
            e.tags = doc.meta.tags.clone();
        }
        self.write_index()
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| self.dir.join(&e.file) == path)
    }

    pub fn delete(&mut self, path: &Path) -> Result<()> {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        self.forget(path)
    }

    /// Drop `path` from the index without touching the file (it was moved
    /// elsewhere, e.g. to the recycle bin).
    pub fn forget(&mut self, path: &Path) -> Result<()> {
        self.entries.retain(|e| self.dir.join(&e.file) != path);
        self.write_index()
    }

    /// Rename the library document at `path` to `name` (without extension);
    /// returns the new path. Fails if a file of that name exists.
    pub fn rename(&mut self, path: &Path, name: &str) -> Result<PathBuf> {
        let file = format!("{name}.{}", snapcraft_io::EXTENSION);
        let to = self.dir.join(&file);
        if to.exists() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("“{name}” already exists in the library"),
            )
            .into());
        }
        std::fs::rename(path, &to)?;
        if let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| self.dir.join(&e.file) == path)
        {
            e.file = file;
        }
        self.write_index()?;
        Ok(to)
    }

    /// Case-insensitive search over file name, source and tags.
    pub fn search(&self, q: &str) -> Vec<&Entry> {
        let q = q.to_lowercase();
        self.entries
            .iter()
            .filter(|e| {
                q.is_empty()
                    || e.file.to_lowercase().contains(&q)
                    || e.source
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&q))
                    || e.tags.iter().any(|t| t.to_lowercase().contains(&q))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_list_delete() {
        let dir = std::env::temp_dir().join(format!("snapcraft-lib-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut lib = Library::open(&dir).unwrap();
        let mut doc = Document::default();
        doc.meta.source = Some("Notepad".into());
        let p1 = lib.add(&doc).unwrap();
        let p2 = lib.add(&doc).unwrap();
        assert_ne!(p1, p2);
        assert_eq!(lib.entries().len(), 2);
        assert_eq!(lib.search("notepad").len(), 2);
        let lib2 = Library::open(&dir).unwrap();
        assert_eq!(lib2.entries().len(), 2);
        lib.delete(&p1).unwrap();
        assert_eq!(lib.entries().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_and_forget() {
        let dir = std::env::temp_dir().join(format!("snapcraft-lib-ren-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut lib = Library::open(&dir).unwrap();
        let p = lib.add(&Document::default()).unwrap();
        let q = lib.add(&Document::default()).unwrap();
        let renamed = lib.rename(&p, "Login screen").unwrap();
        assert!(renamed.ends_with("Login screen.snapcraft") && renamed.exists() && !p.exists());
        assert!(lib.contains(&renamed));
        // A name that is taken is refused and nothing changes.
        assert!(lib.rename(&q, "Login screen").is_err());
        assert!(q.exists() && lib.contains(&q));
        // The renamed entry survives reopening.
        assert!(Library::open(&dir).unwrap().contains(&renamed));
        lib.forget(&q).unwrap();
        assert!(!lib.contains(&q) && q.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
