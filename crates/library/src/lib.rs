//! Capture library: every capture is auto-saved as a `.peekture` file in
//! the library folder, with a small JSON index for fast listing/search.
//!
//! The files are the Library; the index only saves reading them all. When it
//! cannot be written (a virus scanner or a sync client holds it) the capture is
//! saved all the same: the index is written with the next change or on exit
//! ([`Library::flush`]), and [`Library::open`] reads the files it does not list.

use chrono::{DateTime, Local, NaiveDateTime};
use peekture_doc::Document;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Doc(#[from] peekture_io::IoError),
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
    /// The index on disk lacks a change.
    index_behind: bool,
    /// Files the index does not list, or changed after it was written, with the
    /// time of their last change; the newest is last ([`Library::catch_up`]).
    unread: Vec<(String, SystemTime)>,
}

const INDEX: &str = "index.json";

/// How a new capture's file is named, from the time it was added.
const NAME_FORMAT: &str = "%Y-%m-%d %H.%M.%S";

/// How long [`Library::open`] reads files the index does not list. Usually
/// there are none; all of them, thousands, when the index is lost.
const OPEN_READS_FOR: Duration = Duration::from_millis(300);

impl Library {
    /// Open (creating if needed) the library at `dir`. Files the index does not
    /// list are read for a moment only; [`Self::catch_up`] reads the rest.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        Self::open_within(dir.into(), OPEN_READS_FOR)
    }

    /// [`Self::open`], reading files the index does not list for `budget`.
    pub fn open_within(dir: PathBuf, budget: Duration) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        // Waiting for one another program holds: taken as missing, it would be
        // written anew, with other dates
        // (`an_index_held_at_the_start_is_waited_for`).
        let index = peekture_io::read_when_free(&dir.join(INDEX));
        if let Err(e) = &index
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("the Library's index cannot be read: {e}");
        }
        let mut entries: Vec<Entry> = index
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut files: HashMap<String, SystemTime> = std::fs::read_dir(&dir)?
            .flatten()
            .filter_map(|f| {
                let m = f.metadata().ok().filter(|m| m.is_file())?;
                Some((f.file_name().into_string().ok()?, m.modified().ok()?))
            })
            .collect();
        let mut unread = Vec::new();
        // Drop index rows whose file vanished; a file saved after its row was
        // written is read again (the row is written after the file).
        entries.retain(|e| {
            let Some(changed) = files.remove(&e.file) else {
                return false;
            };
            if DateTime::<Local>::from(changed) > e.modified {
                unread.push((e.file.clone(), changed));
            }
            true
        });
        let new = files.into_iter();
        unread.extend(new.filter(|(f, _)| peekture_io::is_peekture(Path::new(f))));
        unread.sort_by_key(|(_, changed)| *changed);
        let mut library = Self {
            dir,
            entries,
            index_behind: false,
            unread,
        };
        library.catch_up(budget);
        Ok(library)
    }

    /// Read files the index does not list, the newest first, for about
    /// `budget` (at least one); returns whether more are left. A file that is no
    /// capture, or a damaged one, is passed over
    /// (`foreign_and_damaged_files_are_passed_over`). With the last one read, the
    /// index is written: not only on exit, which a killed program does not reach.
    pub fn catch_up(&mut self, budget: Duration) -> bool {
        if self.unread.is_empty() {
            // Not `flush`: called every frame, it would wait for a held index
            // each time.
            return false;
        }
        let start = Instant::now();
        while let Some((file, changed)) = self.unread.pop() {
            match peekture_io::summary(&self.dir.join(&file)) {
                Ok(s) => self.take_in(file, changed.into(), s),
                Err(e) => log::warn!("Library: {file} is not listed: {e}"),
            }
            if start.elapsed() >= budget {
                break;
            }
        }
        let more = !self.unread.is_empty();
        if !more {
            self.flush();
        }
        more
    }

    /// List `file` with what it says about itself.
    fn take_in(&mut self, file: String, changed: DateTime<Local>, s: peekture_io::Summary) {
        self.index_behind = true;
        if let Some(e) = self.entries.iter_mut().find(|e| e.file == file) {
            e.modified = changed;
            (e.width, e.height) = (s.width, s.height);
            e.tags = s.meta.tags;
            return;
        }
        let created = added_at(&file)
            .or_else(|| {
                let at = DateTime::parse_from_rfc3339(s.meta.captured_at.as_deref()?);
                Some(at.ok()?.with_timezone(&Local))
            })
            .unwrap_or(changed);
        let older = self.entries.iter().position(|e| e.created <= created);
        self.entries.insert(
            older.unwrap_or(self.entries.len()),
            Entry {
                file,
                created,
                modified: changed,
                width: s.width,
                height: s.height,
                source: s.meta.source,
                tags: s.meta.tags,
            },
        );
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

    /// Write the index if it lacks a change. Failing is no failure of the
    /// change itself, which is in the files
    /// (`a_capture_is_saved_though_the_index_cannot_be_written`): it is written
    /// the next time.
    pub fn flush(&mut self) {
        if !self.index_behind {
            return;
        }
        let written = serde_json::to_vec_pretty(&self.entries)
            .map_err(peekture_io::IoError::from)
            .and_then(|json| peekture_io::write_atomic(&self.dir.join(INDEX), &json));
        match written {
            Ok(()) => self.index_behind = false,
            Err(e) => log::warn!("the Library's index was not written, trying later: {e}"),
        }
    }

    fn index_changed(&mut self) {
        self.index_behind = true;
        self.flush();
    }

    /// Store a new capture; returns its path. An error means that its file is
    /// not written.
    pub fn add(&mut self, doc: &Document) -> Result<PathBuf> {
        let now = Local::now();
        let stem = now.format(NAME_FORMAT).to_string();
        let mut file = format!("{stem}.{}", peekture_io::EXTENSION);
        let mut n = 1;
        while self.dir.join(&file).exists() {
            n += 1;
            file = format!("{stem} ({n}).{}", peekture_io::EXTENSION);
        }
        let path = self.dir.join(&file);
        peekture_io::save(doc, &path)?;
        self.entries.insert(
            0,
            Entry {
                file,
                created: now,
                // After the file was written: an older one reads as out of
                // date ([`Self::open`]).
                modified: Local::now(),
                width: doc.width(),
                height: doc.height(),
                source: doc.meta.source.clone(),
                tags: doc.meta.tags.clone(),
            },
        );
        self.index_changed();
        Ok(path)
    }

    /// Save changes to an existing library document. An error means that its
    /// file is not written.
    pub fn update(&mut self, path: &Path, doc: &Document) -> Result<()> {
        peekture_io::save(doc, path)?;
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
        self.index_changed();
        Ok(())
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| self.dir.join(&e.file) == path)
    }

    pub fn delete(&mut self, path: &Path) -> Result<()> {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        self.forget(path);
        Ok(())
    }

    /// Drop `path` from the index without touching the file (it was moved
    /// elsewhere, e.g. to the recycle bin).
    pub fn forget(&mut self, path: &Path) {
        self.entries.retain(|e| self.dir.join(&e.file) != path);
        self.index_changed();
    }

    /// Rename the library document at `path` to `name` (without extension);
    /// returns the new path. Fails if another file has that name.
    pub fn rename(&mut self, path: &Path, name: &str) -> Result<PathBuf> {
        // Typed with its extension, it does not get a second one.
        let file = if peekture_io::is_peekture(Path::new(name)) {
            name.to_owned()
        } else {
            format!("{name}.{}", peekture_io::EXTENSION)
        };
        let to = self.dir.join(&file);
        if peekture_io::name_taken(path, &to) {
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
        self.index_changed();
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

/// When a capture was added, from the name [`Library::add`] gave its file.
fn added_at(file: &str) -> Option<DateTime<Local>> {
    // "2026-01-31 09.05.00.peekture", "2026-01-31 09.05.00 (2).peekture".
    let stem = Path::new(file).file_stem()?.to_str()?;
    let time = stem.split(" (").next()?;
    let at = NaiveDateTime::parse_from_str(time, NAME_FORMAT).ok()?;
    at.and_local_timezone(Local).earliest()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty library folder for the test `name`.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("peekture-lib-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn capture(source: &str, tag: &str) -> Document {
        let mut doc = Document::default();
        doc.meta.source = Some(source.into());
        doc.meta.tags = vec![tag.into()];
        doc
    }

    /// Nothing can be written to the index until [`free`] gives it back as it was.
    fn lock(dir: &Path) {
        std::fs::rename(dir.join(INDEX), dir.join("index.old")).ok();
        std::fs::create_dir(dir.join(INDEX)).unwrap();
    }

    fn free(dir: &Path) {
        std::fs::remove_dir(dir.join(INDEX)).unwrap();
        std::fs::rename(dir.join("index.old"), dir.join(INDEX)).ok();
    }

    /// An index another program holds: the capture was reported as not
    /// saved, and saved again it was there twice.
    #[test]
    fn a_capture_is_saved_though_the_index_cannot_be_written() {
        let dir = folder("held");
        let mut lib = Library::open(&dir).unwrap();
        let old = lib.add(&capture("Notepad", "one")).unwrap();
        lock(&dir);
        lib.update(&old, &capture("Notepad", "changed")).unwrap();
        let new = lib.add(&capture("Paint", "two")).unwrap();
        let renamed = lib.add(&capture("Browser", "three")).unwrap();
        let renamed = lib.rename(&renamed, "Login").unwrap();
        let listed = lib.entries().to_vec();
        assert_eq!(listed.len(), 3);

        // Never written: a restart reads what the old index lacks.
        free(&dir);
        let again = Library::open(&dir).unwrap();
        assert_eq!(again.entries().len(), 3);
        for path in [&old, &new, &renamed] {
            let find = |lib: &Library| {
                let mut all = lib.entries().iter();
                all.find(|e| lib.path_of(e) == *path).unwrap().clone()
            };
            let (was, is) = (find(&lib), find(&again));
            assert_eq!((&is.tags, &is.source), (&was.tags, &was.source));
            assert_eq!((is.width, is.height), (was.width, was.height));
            let apart = (is.created - was.created).num_seconds().abs();
            assert!(apart <= 1, "{was:?} {is:?}");
        }

        // Free again: the next change, or the exit, writes all of it.
        lib.flush();
        let json = std::fs::read(dir.join(INDEX)).unwrap();
        let written: Vec<Entry> = serde_json::from_slice(&json).unwrap();
        assert_eq!(written, listed);
        let mut again = Library::open_within(dir.clone(), Duration::ZERO).unwrap();
        assert!(!again.catch_up(Duration::ZERO));
        assert_eq!(again.entries(), listed, "read again");

        // A capture whose own file cannot be written is still an error.
        std::fs::remove_file(&new).unwrap();
        std::fs::create_dir(&new).unwrap();
        assert!(lib.update(&new, &capture("Paint", "two")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An index a virus scanner reads at the start is waited for: taken as
    /// missing, it lost the dates it held.
    #[cfg(windows)]
    #[test]
    fn an_index_held_at_the_start_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = folder("held-start");
        let mut lib = Library::open(&dir).unwrap();
        lib.add(&capture("Notepad", "one")).unwrap();
        lib.entries[0].created -= chrono::Duration::days(400);
        lib.index_changed();
        let mut options = std::fs::OpenOptions::new();
        let held = options.read(true).share_mode(0).open(dir.join(INDEX));
        let held = held.unwrap();
        assert!(std::fs::read(dir.join(INDEX)).is_err());
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        let again = Library::open(&dir).unwrap();
        holder.join().unwrap();
        assert_eq!(again.entries(), lib.entries());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Deleted while the index cannot be written, a capture stays deleted;
    /// so does one deleted from the folder by hand.
    #[test]
    fn a_deleted_capture_does_not_come_back() {
        let dir = folder("deleted");
        let mut lib = Library::open(&dir).unwrap();
        let paths = [0, 1, 2].map(|_| lib.add(&Document::default()).unwrap());
        lock(&dir);
        lib.delete(&paths[0]).unwrap();
        assert_eq!(lib.entries().len(), 2);
        std::fs::remove_file(&paths[1]).unwrap();
        free(&dir);
        let lib = Library::open(&dir).unwrap();
        assert_eq!(lib.entries().len(), 1);
        assert!(lib.contains(&paths[2]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files that only have the name, and damaged ones, do not keep the
    /// Library from opening; nor does a damaged index, rebuilt from the files.
    #[test]
    fn foreign_and_damaged_files_are_passed_over() {
        let dir = folder("foreign");
        let mut lib = Library::open(&dir).unwrap();
        let good = lib.add(&capture("Notepad", "tag")).unwrap();
        let bytes = std::fs::read(&good).unwrap();
        std::fs::copy(&good, dir.join("2020-01-31 09.05.00 (2).peekture")).unwrap();
        // The length of a name, or of doc.json, far past the end.
        let long = |at: usize| {
            let mut b = bytes.clone();
            b[at..at + 4].fill(0xff);
            b
        };
        for (name, content) in [
            ("empty", Vec::new()),
            ("text", b"Peekture? Not at all.".to_vec()),
            ("cut", bytes[..60].to_vec()),
            ("long name", long(16)),
            ("long entry", long(28)),
        ] {
            std::fs::write(dir.join(format!("{name}.peekture")), content).unwrap();
        }
        std::fs::create_dir(dir.join("folder.peekture")).unwrap();
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        for index in ["[]", "{ damaged"] {
            std::fs::write(dir.join(INDEX), index).unwrap();
            // Time enough on a busy machine.
            let lib = Library::open_within(dir.clone(), Duration::from_secs(60)).unwrap();
            let found = lib.entries();
            assert_eq!(found.len(), 2, "{found:?}");
            assert_eq!(lib.path_of(&found[0]), good, "the newest first");
            assert_eq!(found[1].tags, ["tag"]);
            let created = found[1].created.format("%Y-%m-%d %H:%M").to_string();
            assert_eq!(created, "2020-01-31 09:05");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Thousands of files not in the index are not read while the program
    /// starts: a part, the newest first, and the rest later.
    #[test]
    fn many_unlisted_files_are_read_a_few_at_a_time() {
        let dir = folder("many");
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = peekture_io::to_bytes(&Document::default()).unwrap();
        for i in 0..40 {
            std::fs::write(dir.join(format!("{i:03}.peekture")), &bytes).unwrap();
        }
        let mut lib = Library::open_within(dir.clone(), Duration::ZERO).unwrap();
        assert_eq!(lib.entries().len(), 1, "read all at once");
        let mut read = 2;
        while lib.catch_up(Duration::ZERO) {
            assert_eq!(lib.entries().len(), read);
            read += 1;
        }
        assert_eq!(lib.entries().len(), 40);
        // Killed now: the index was written with the last one.
        drop(lib);
        let lib = Library::open_within(dir.clone(), Duration::ZERO).unwrap();
        assert_eq!(lib.entries().len(), 40, "listed now");
        assert!(lib.unread.is_empty(), "{:?}", lib.unread);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_list_delete() {
        let dir = std::env::temp_dir().join(format!("peekture-lib-test-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("peekture-lib-ren-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut lib = Library::open(&dir).unwrap();
        let p = lib.add(&Document::default()).unwrap();
        let q = lib.add(&Document::default()).unwrap();
        let renamed = lib.rename(&p, "Login screen").unwrap();
        assert!(renamed.ends_with("Login screen.peekture") && renamed.exists() && !p.exists());
        assert!(lib.contains(&renamed));
        // A name that is taken is refused and nothing changes.
        assert!(lib.rename(&q, "Login screen").is_err());
        assert!(q.exists() && lib.contains(&q));
        // Nor, where case makes no other file, one that differs from it in case.
        if dir.join("LOGIN SCREEN.peekture").exists() {
            assert!(lib.rename(&q, "LOGIN screen").is_err());
            assert!(q.exists() && lib.contains(&q));
        }
        // The case of its own name can change.
        let renamed = lib.rename(&renamed, "login Screen").unwrap();
        let on_disk = || std::fs::read_dir(&dir).unwrap().flatten();
        assert!(on_disk().any(|f| f.file_name() == "login Screen.peekture"));
        assert!(lib.contains(&renamed));
        let renamed = lib.rename(&renamed, "v1.2.peekture").unwrap();
        assert!(renamed.ends_with("v1.2.peekture") && lib.contains(&renamed));
        // The renamed entry survives reopening.
        assert!(Library::open(&dir).unwrap().contains(&renamed));
        lib.forget(&q);
        assert!(!lib.contains(&q) && q.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
