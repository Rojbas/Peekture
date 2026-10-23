//! Crash recovery: every few seconds each capture with unsaved changes is
//! written to `<data>/recovery/<session>/<tab id>.snapcraft`, next to a small
//! JSON file naming where it came from. A clean exit removes the session
//! folder; one left behind by a crash is offered by File ▸ Recover….
//!
//! A worker thread does the writing (encoding a large capture takes a while)
//! and touches `alive` regularly, so a second SnapCraft running at the same
//! time never takes this session's files for a crashed one.

use crate::editor::Tab;
use serde::{Deserialize, Serialize};
use snapcraft_doc::Document;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// How often changed captures are written.
const INTERVAL: Duration = Duration::from_secs(20);
/// How often the worker marks the session alive.
const HEARTBEAT: Duration = Duration::from_secs(20);
/// A session not marked alive for this long ended without cleaning up.
const STALE: Duration = Duration::from_secs(120);
const ALIVE: &str = "alive";

/// What a recovery file was.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Meta {
    title: String,
    /// The file the capture belonged to, if any.
    path: Option<PathBuf>,
    /// When it was written, for the list ("2026-10-23 14:05").
    saved: String,
}

/// A capture left behind by a session that did not close properly.
#[derive(Clone, Debug)]
pub struct Recovered {
    pub file: PathBuf,
    pub title: String,
    pub path: Option<PathBuf>,
    pub saved: String,
}

enum Job {
    Write {
        id: u64,
        doc: Box<Document>,
        meta: Meta,
    },
    Remove {
        id: u64,
    },
    /// Delete an old session's folder (after its captures were reopened).
    RemoveDir(PathBuf),
}

pub struct Recovery {
    root: PathBuf,
    session: PathBuf,
    /// Tab id → document version on disk.
    written: HashMap<u64, u64>,
    last: Option<Instant>,
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
}

impl Recovery {
    /// Start a session below `root` (`<data>/recovery`).
    pub fn start(root: PathBuf) -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or_default();
        let session = root.join(format!("{}-{stamp}", std::process::id()));
        let (tx, rx) = channel();
        let dir = session.clone();
        let worker = std::thread::Builder::new()
            .name("recovery".into())
            .spawn(move || work(&dir, &rx))
            .map_err(|e| log::warn!("crash recovery is off: {e}"))
            .ok();
        Self {
            root,
            session,
            written: HashMap::new(),
            last: None,
            jobs: worker.is_some().then_some(tx),
            worker,
        }
    }

    /// Captures from sessions that ended without cleaning up, oldest first.
    /// Empty leftover folders are removed.
    pub fn find(&self) -> Vec<Recovered> {
        let mut found = Vec::new();
        for dir in self.stale_sessions() {
            let before = found.len();
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.flatten() {
                    let file = e.path();
                    if !snapcraft_io::is_snapcraft(&file) {
                        continue;
                    }
                    let meta: Option<Meta> = std::fs::read(file.with_extension("json"))
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok());
                    let meta = meta.unwrap_or_else(|| Meta {
                        title: "Untitled".into(),
                        path: None,
                        saved: String::new(),
                    });
                    found.push(Recovered {
                        file,
                        title: meta.title,
                        path: meta.path,
                        saved: meta.saved,
                    });
                }
            }
            if found.len() == before {
                std::fs::remove_dir_all(&dir).ok();
            }
        }
        found.sort_by(|a, b| a.saved.cmp(&b.saved));
        found
    }

    fn stale_sessions(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|d| d.is_dir() && *d != self.session)
            .filter(|d| {
                std::fs::metadata(d.join(ALIVE))
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_none_or(|age| age > STALE)
            })
            .collect()
    }

    /// Write changed captures and drop the files of saved or closed ones;
    /// at most every [`INTERVAL`] unless `now`.
    pub fn tick(&mut self, tabs: &[Tab], now: bool) {
        if !now && self.last.is_some_and(|t| t.elapsed() < INTERVAL) {
            return;
        }
        self.last = Some(Instant::now());
        let Some(jobs) = &self.jobs else { return };
        let mut keep = Vec::new();
        for t in tabs.iter().filter(|t| t.dirty) {
            keep.push(t.id);
            if self.written.get(&t.id) == Some(&t.version) {
                continue;
            }
            let meta = Meta {
                title: t.title(),
                path: t.path.clone(),
                saved: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            };
            if jobs
                .send(Job::Write {
                    id: t.id,
                    doc: Box::new(t.doc.clone()),
                    meta,
                })
                .is_ok()
            {
                self.written.insert(t.id, t.version);
            }
        }
        let gone: Vec<u64> = self
            .written
            .keys()
            .filter(|id| !keep.contains(id))
            .copied()
            .collect();
        for id in gone {
            self.written.remove(&id);
            jobs.send(Job::Remove { id }).ok();
        }
    }

    /// Remove the folders `recovered` came from, after anything queued so far
    /// (the reopened captures' new recovery files) has been written.
    pub fn forget(&self, recovered: &[Recovered]) {
        let mut dirs: Vec<PathBuf> = recovered
            .iter()
            .filter_map(|r| r.file.parent().map(Path::to_path_buf))
            .filter(|d| d.starts_with(&self.root) && *d != self.session)
            .collect();
        dirs.dedup();
        for d in dirs {
            match &self.jobs {
                Some(jobs) => {
                    jobs.send(Job::RemoveDir(d)).ok();
                }
                None => {
                    std::fs::remove_dir_all(d).ok();
                }
            }
        }
    }
}

impl Drop for Recovery {
    /// A clean exit: nothing to recover from this session.
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(w) = self.worker.take() {
            w.join().ok();
        }
        std::fs::remove_dir_all(&self.session).ok();
    }
}

fn work(session: &Path, jobs: &Receiver<Job>) {
    let alive = || {
        if std::fs::create_dir_all(session).is_ok() {
            std::fs::write(session.join(ALIVE), b"").ok();
        }
    };
    alive();
    let mut beat = Instant::now();
    loop {
        match jobs.recv_timeout(HEARTBEAT) {
            Ok(job) => run(session, job),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if beat.elapsed() >= HEARTBEAT {
            alive();
            beat = Instant::now();
        }
    }
}

fn run(session: &Path, job: Job) {
    match job {
        Job::Write { id, doc, meta } => {
            let file = session.join(format!("{id}.{}", snapcraft_io::EXTENSION));
            let written = std::fs::create_dir_all(session)
                .map_err(snapcraft_io::IoError::from)
                .and_then(|()| snapcraft_io::save(&doc, &file))
                .and_then(|()| {
                    let json = serde_json::to_vec(&meta)?;
                    snapcraft_io::write_atomic(&file.with_extension("json"), &json)
                });
            if let Err(e) = written {
                log::warn!("writing recovery file {} failed: {e}", file.display());
            }
        }
        Job::Remove { id } => {
            let file = session.join(format!("{id}.{}", snapcraft_io::EXTENSION));
            std::fs::remove_file(&file).ok();
            std::fs::remove_file(file.with_extension("json")).ok();
        }
        Job::RemoveDir(dir) => {
            std::fs::remove_dir_all(dir).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn wait_for(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn tab(w: u32) -> Tab {
        let mut t = Tab::new(Document::new(image::RgbaImage::new(w, 4)), None);
        t.dirty = true;
        t
    }

    #[test]
    fn unsaved_captures_survive_a_crash_and_a_clean_exit_leaves_nothing() {
        let root = std::env::temp_dir().join(format!("snapcraft-recovery-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();

        // A session that "crashes": its folder is left, and it stops beating.
        let mut crashed = Recovery::start(root.clone());
        let mut tabs = vec![tab(5), tab(6)];
        tabs[1].path = Some(PathBuf::from("C:/shots/b.png"));
        crashed.tick(&tabs, true);
        let dir = crashed.session.clone();
        let file = dir.join(format!("{}.snapcraft", tabs[1].id));
        wait_for("recovery files", || file.with_extension("json").exists());
        // Saving the first tab drops its file.
        tabs[0].dirty = false;
        crashed.tick(&tabs, true);
        let first = dir.join(format!("{}.snapcraft", tabs[0].id));
        wait_for("removal", || !first.exists());
        std::mem::forget(crashed);

        // A live session is not offered for recovery…
        let next = Recovery::start(root.clone());
        assert!(next.find().is_empty());
        // …a stale one is.
        let old = SystemTime::now() - Duration::from_secs(600);
        std::fs::File::options()
            .write(true)
            .open(dir.join(ALIVE))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let found = next.find();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some(Path::new("C:/shots/b.png")));
        assert_eq!(found[0].title, "b");
        assert_eq!(snapcraft_io::load(&found[0].file).unwrap().width(), 6);

        next.forget(&found);
        wait_for("old session removed", || !dir.exists());
        let session = next.session.clone();
        drop(next);
        assert!(!session.exists());
        std::fs::remove_dir_all(&root).ok();
    }
}
