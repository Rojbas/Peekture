//! Crash recovery: every few seconds each capture with unsaved changes (text
//! still being typed included) is written to
//! `<data>/recovery/<session>/<tab id>.peekture`, next to a small JSON file
//! naming where it came from. A clean exit removes the session folder; one
//! left behind by a crash is offered by File ▸ Recover….
//!
//! A worker thread does the writing (encoding a large capture takes a while)
//! and touches `alive` regularly, so a second Peekture running at the same
//! time never takes this session's files for a crashed one.
//!
//! When Windows ends the session (shut down, restart, sign out) it ends the
//! program without the clean exit: [`Recovery::at_session_end`] then writes
//! the newest state of every unsaved capture at once and marks the session
//! ended, so the next start offers them straight away.

use crate::editor::Tab;
use peekture_doc::Document;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// How often changed captures are written.
const INTERVAL: Duration = Duration::from_secs(20);
/// How often the worker marks the session alive.
const HEARTBEAT: Duration = Duration::from_secs(20);
/// A session not marked alive for this long ended without cleaning up.
const STALE: Duration = Duration::from_secs(120);
const ALIVE: &str = "alive";
/// Written when Windows ended the session: the program ends right after,
/// so its captures are offered at the next start, however recently it was
/// marked alive.
const ENDED: &str = "ended";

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
    /// Bring capture `id`'s files to what is wanted now ([`Shared::wanted`]).
    Capture(u64),
    /// Delete an old session's folder (after its captures were reopened).
    RemoveDir(PathBuf),
    /// Answer once everything queued before is done.
    Sync(Sender<()>),
}

/// What a capture's recovery files are to become.
enum Wanted {
    Written {
        version: u64,
        doc: Box<Document>,
        meta: Meta,
    },
    Removed,
}

/// A capture with unsaved changes as it is now: version, document, title
/// and the file it belongs to.
type Unsaved = (u64, Box<Document>, String, Option<PathBuf>);

/// What the end of the session needs, shared with the worker.
#[derive(Default)]
struct Shared {
    /// Tab id → the newest wish for its files that the worker has not taken
    /// yet, with a [`Job::Capture`] queued for each. One a capture: while the
    /// disk is slow, each state queued would keep its pixels in memory
    /// (`only_the_newest_state_of_a_capture_waits_to_be_written`).
    wanted: Mutex<HashMap<u64, Wanted>>,
    /// Tab id → the newest state of each capture with unsaved changes.
    unsaved: Mutex<HashMap<u64, Unsaved>>,
    /// Tab id → the version whose recovery file is on disk.
    on_disk: Mutex<HashMap<u64, u64>>,
    /// Held while recovery files are written or removed, so the worker and
    /// the end of the session never write the same file at once.
    io: Mutex<()>,
    /// Set once the end of the session wrote its files: the worker writes
    /// nothing more, so no older copy still queued replaces a newer one.
    ended: std::sync::atomic::AtomicBool,
}

/// Whether `t` gets a recovery copy: it has changes no file holds, or an edit
/// in progress (`editing`, [`crate::editor::Editor::half_done`]) changed it.
/// Typing is no step in the history until it ends, so a crash lost the text
/// typed in a capture saved before (`text_being_typed_has_a_recovery_copy`).
fn needs_copy(t: &Tab, editing: Option<u64>) -> bool {
    t.unsaved() || editing == Some(t.id)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Recovery {
    root: PathBuf,
    session: PathBuf,
    shared: Arc<Shared>,
    /// Tab id → document version on disk.
    written: HashMap<u64, u64>,
    last: Option<Instant>,
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
    /// Leave the session's files on dropping (see [`Recovery::end_unconfirmed`]).
    keep: bool,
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
        let shared = Arc::new(Shared::default());
        let for_worker = shared.clone();
        let worker = std::thread::Builder::new()
            .name("recovery".into())
            .spawn(move || work(&dir, &rx, &for_worker))
            .map_err(|e| log::warn!("crash recovery is off: {e}"))
            .ok();
        Self {
            root,
            session,
            shared,
            written: HashMap::new(),
            last: None,
            jobs: worker.is_some().then_some(tx),
            worker,
            keep: false,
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
                    if !peekture_io::is_peekture(&file) {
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
                if d.join(ENDED).exists() {
                    return true;
                }
                std::fs::metadata(d.join(ALIVE))
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_none_or(|age| age > STALE)
            })
            .collect()
    }

    /// Write changed captures and drop the files of saved or closed ones;
    /// at most every [`INTERVAL`] unless `now`. `editing`: the capture an edit
    /// in progress has changed ([`crate::editor::Editor::half_done`]).
    pub fn tick(&mut self, tabs: &[Tab], editing: Option<u64>, now: bool) {
        // Every frame: the newest state, for the end of the session.
        {
            let mut unsaved = lock(&self.shared.unsaved);
            for t in tabs.iter().filter(|t| needs_copy(t, editing)) {
                if unsaved.get(&t.id).is_none_or(|u| u.0 != t.version) {
                    let u = (
                        t.version,
                        Box::new(t.doc.clone()),
                        t.title(),
                        t.path.clone(),
                    );
                    unsaved.insert(t.id, u);
                }
            }
            unsaved.retain(|id, _| tabs.iter().any(|t| t.id == *id && needs_copy(t, editing)));
        }
        if !now && self.last.is_some_and(|t| t.elapsed() < INTERVAL) {
            return;
        }
        self.last = Some(Instant::now());
        let Some(jobs) = &self.jobs else { return };
        let mut keep = Vec::new();
        for t in tabs.iter().filter(|t| needs_copy(t, editing)) {
            keep.push(t.id);
            if self.written.get(&t.id) == Some(&t.version) {
                continue;
            }
            let meta = Meta {
                title: t.title(),
                path: t.path.clone(),
                saved: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            };
            let wanted = Wanted::Written {
                version: t.version,
                doc: Box::new(t.doc.clone()),
                meta,
            };
            if want(jobs, &self.shared, t.id, wanted) {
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
            want(jobs, &self.shared, id, Wanted::Removed);
        }
    }

    /// Whether `t` as it is now has a copy on disk, after waiting for what is
    /// queued.
    pub fn has_copy(&self, t: &Tab) -> bool {
        let (done, wait) = channel();
        let queued = self.jobs.as_ref().map(|j| j.send(Job::Sync(done)));
        if matches!(queued, Some(Ok(()))) {
            wait.recv().ok();
        }
        lock(&self.shared.on_disk).get(&t.id) == Some(&t.version)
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

    /// The program ends without the Editor's own exit (macOS ends it so at
    /// log-out and shutdown): write what is queued, then what is newer
    /// ([`Self::at_session_end`]), and keep the files for the next start.
    pub fn end_unconfirmed(mut self, tabs: &[Tab], editing: Option<u64>) {
        self.tick(tabs, editing, false);
        self.jobs = None;
        if let Some(w) = self.worker.take() {
            w.join().ok();
        }
        (self.at_session_end())();
        self.keep = true;
    }

    /// What to do when Windows ends the session (shut down, restart, sign
    /// out), which ends this program as soon as it returns, without a clean
    /// exit: write every capture with unsaved changes whose newest state is
    /// not on disk yet, drop the files of the ones saved since, and mark the
    /// session ended, so the next start offers them (File ▸ Recover) at once.
    /// Runs on the window's thread; it never asks anything.
    pub fn at_session_end(&self) -> impl Fn() + Send + Sync + 'static {
        let (shared, session) = (self.shared.clone(), self.session.clone());
        move || {
            let _io = lock(&shared.io);
            shared
                .ended
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let unsaved: Vec<(u64, Unsaved)> = {
                let on_disk = lock(&shared.on_disk);
                lock(&shared.unsaved)
                    .iter()
                    .filter(|(id, u)| on_disk.get(id) != Some(&u.0))
                    .map(|(id, u)| (*id, u.clone()))
                    .collect()
            };
            for (id, (version, doc, title, path)) in unsaved {
                let meta = Meta {
                    title,
                    path,
                    saved: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                };
                if write(&session, id, &doc, &meta) {
                    lock(&shared.on_disk).insert(id, version);
                }
            }
            let saved: Vec<u64> = {
                let unsaved = lock(&shared.unsaved);
                lock(&shared.on_disk)
                    .keys()
                    .filter(|id| !unsaved.contains_key(id))
                    .copied()
                    .collect()
            };
            for id in saved {
                remove(&session, id);
            }
            if std::fs::create_dir_all(&session).is_ok() {
                std::fs::write(session.join(ENDED), b"").ok();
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
        if !self.keep {
            std::fs::remove_dir_all(&self.session).ok();
        }
    }
}

/// Have capture `id`'s files brought to `wanted`, in place of what still waits
/// for it; false when the worker is gone.
fn want(jobs: &Sender<Job>, shared: &Shared, id: u64, wanted: Wanted) -> bool {
    let waiting = lock(&shared.wanted).insert(id, wanted).is_some();
    waiting || jobs.send(Job::Capture(id)).is_ok()
}

fn work(session: &Path, jobs: &Receiver<Job>, shared: &Shared) {
    let alive = || {
        if std::fs::create_dir_all(session).is_ok() {
            std::fs::write(session.join(ALIVE), b"").ok();
        }
    };
    alive();
    let mut beat = Instant::now();
    loop {
        match jobs.recv_timeout(HEARTBEAT) {
            Ok(job) => run(session, job, shared),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if beat.elapsed() >= HEARTBEAT {
            alive();
            beat = Instant::now();
        }
    }
}

fn run(session: &Path, job: Job, shared: &Shared) {
    let _io = lock(&shared.io);
    if shared.ended.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    match job {
        Job::Capture(id) => {
            let wanted = lock(&shared.wanted).remove(&id);
            match wanted {
                Some(Wanted::Written { version, doc, meta }) => {
                    if write(session, id, &doc, &meta) {
                        lock(&shared.on_disk).insert(id, version);
                    }
                }
                Some(Wanted::Removed) => {
                    // Forgotten too: needed again as it was, it is written again.
                    lock(&shared.on_disk).remove(&id);
                    remove(session, id);
                }
                None => {}
            }
        }
        Job::RemoveDir(dir) => {
            std::fs::remove_dir_all(dir).ok();
        }
        Job::Sync(done) => {
            done.send(()).ok();
        }
    }
}

/// Write capture `id`'s recovery file and its description; false (logged)
/// when that failed.
fn write(session: &Path, id: u64, doc: &Document, meta: &Meta) -> bool {
    let file = session.join(format!("{id}.{}", peekture_io::EXTENSION));
    let written = std::fs::create_dir_all(session)
        .map_err(peekture_io::IoError::from)
        .and_then(|()| peekture_io::save(doc, &file))
        .and_then(|()| {
            let json = serde_json::to_vec(meta)?;
            peekture_io::write_atomic(&file.with_extension("json"), &json)
        });
    if let Err(e) = &written {
        log::warn!("writing recovery file {} failed: {e}", file.display());
    }
    written.is_ok()
}

fn remove(session: &Path, id: u64) {
    let file = session.join(format!("{id}.{}", peekture_io::EXTENSION));
    std::fs::remove_file(&file).ok();
    std::fs::remove_file(file.with_extension("json")).ok();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::editor::Editor;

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
        // In no file, so unsaved as it is.
        Tab::new(Document::new(image::RgbaImage::new(w, 4)), None)
    }

    #[test]
    fn unsaved_captures_survive_a_crash_and_a_clean_exit_leaves_nothing() {
        let root = std::env::temp_dir().join(format!("peekture-recovery-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();

        // A session that "crashes": its folder is left, and it stops beating.
        let mut crashed = Recovery::start(root.clone());
        let mut tabs = vec![tab(5), tab(6)];
        tabs[1].path = Some(PathBuf::from("C:/shots/b.png"));
        crashed.tick(&tabs, None, true);
        let dir = crashed.session.clone();
        let file = dir.join(format!("{}.peekture", tabs[1].id));
        wait_for("recovery files", || file.with_extension("json").exists());
        // Saving the first tab drops its file.
        tabs[0].mark_saved();
        crashed.tick(&tabs, None, true);
        let first = dir.join(format!("{}.peekture", tabs[0].id));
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
        assert_eq!(peekture_io::load(&found[0].file).unwrap().width(), 6);

        next.forget(&found);
        wait_for("old session removed", || !dir.exists());
        let session = next.session.clone();
        drop(next);
        assert!(!session.exists());
        std::fs::remove_dir_all(&root).ok();
    }

    /// While the disk is slow, a capture's newest state waits in place of its
    /// older ones, whose pixels are let go; what is on disk afterwards is that
    /// newest state, also when the capture was saved in between, and nothing
    /// for one that ended saved.
    #[test]
    fn only_the_newest_state_of_a_capture_waits_to_be_written() {
        let root = std::env::temp_dir().join(format!("peekture-waiting-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone());
        let shared = rec.shared.clone();
        let mut tabs = vec![tab(5), tab(6), tab(7)];
        let mut old = Vec::new();
        // The worker waits for this lock before it takes anything.
        let slow = lock(&shared.io);
        for step in 1..=5 {
            for t in &mut tabs {
                old.push(Arc::downgrade(&t.doc.base));
                t.doc = Document::new(image::RgbaImage::new(10 * step + t.doc.width() % 10, 4));
                t.version += 1;
            }
            rec.tick(&tabs, None, true);
            if step == 3 {
                // The second is closed and opened again, the third closed.
                rec.tick(tabs.get(..1).unwrap(), None, true);
                tabs.pop();
            }
        }
        let held = old.iter().filter(|w| w.strong_count() > 0).count();
        assert_eq!(held, 0, "states that are not the newest");
        drop(slow);
        assert!(tabs.iter().all(|t| rec.has_copy(t)));
        let mut widths: Vec<u32> = std::fs::read_dir(&rec.session)
            .unwrap()
            .flatten()
            .filter(|e| peekture_io::is_peekture(&e.path()))
            .map(|e| peekture_io::load(&e.path()).unwrap().width())
            .collect();
        widths.sort();
        assert_eq!(widths, [55, 56]);

        // Saved and then unsaved again in the same version.
        rec.tick(&[], None, true);
        rec.tick(&tabs, None, true);
        assert!(tabs.iter().all(|t| rec.has_copy(t)));
        let file = |t: &Tab| rec.session.join(format!("{}.peekture", t.id));
        assert!(tabs.iter().all(|t| file(t).exists()));
        rec.tick(&[], None, true);
        assert!(!tabs.iter().any(|t| rec.has_copy(t)), "removed");
        drop(rec);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Windows ends the program right after the end of the session: what
    /// was unsaved then, newer than the last recovery copy (written every
    /// 20 s), is written at once, and the next start offers it although the
    /// session was marked alive a moment ago. Unsaved work was lost back to
    /// the last copy, and offered only once the session looked stale.
    #[test]
    fn the_end_of_the_session_keeps_the_newest_unsaved_captures() {
        let root = std::env::temp_dir().join(format!("peekture-ending-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone());
        let mut tabs = vec![tab(5)];
        rec.tick(&tabs, None, true);
        let dir = rec.session.clone();
        let file = |t: &Tab| dir.join(format!("{}.peekture", t.id));
        wait_for("first copy", || {
            file(&tabs[0]).with_extension("json").exists()
        });
        // Edited since, and a new capture: within 20 s, so not written yet.
        tabs[0].doc = Document::new(image::RgbaImage::new(9, 4));
        tabs[0].version += 1;
        tabs.push(tab(7));
        rec.tick(&tabs, None, false);
        (rec.at_session_end())();
        let width = |t: &Tab| peekture_io::load(&file(t)).map(|d| d.width()).ok();
        assert_eq!((width(&tabs[0]), width(&tabs[1])), (Some(9), Some(7)));
        // The program is ended here, without its exit.
        std::mem::forget(rec);
        let next = Recovery::start(root.clone());
        let mut found: Vec<u32> = next
            .find()
            .iter()
            .map(|r| peekture_io::load(&r.file).unwrap().width())
            .collect();
        found.sort();
        assert_eq!(found, [7, 9]);
        drop(next);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Text being typed in a capture with nothing else unsaved is copied while
    /// its box stays open, and the copy goes when the text ends as it was. It
    /// had no copy until the box was closed, and a crash lost it.
    #[test]
    fn text_being_typed_has_a_recovery_copy() {
        use peekture_doc::{ObjectKind, Rect, Style};
        let root = std::env::temp_dir().join(format!("peekture-typing-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut doc = Document::new(image::RgbaImage::new(200, 100));
        let id = doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(10.0, 10.0, 120.0, 60.0),
                text: "Price 10".into(),
            },
            Style::default(),
        );
        let mut ed = Editor::default();
        ed.memory = || None;
        ed.open(doc, Some(PathBuf::from("C:/shots/a.peekture")));
        // As the canvas does for each key typed.
        let type_text = |ed: &mut Editor, s: &str| {
            ed.text_edit.as_mut().unwrap().buffer = s.into();
            let o = ed.tab_mut().unwrap().doc.get_mut(id).unwrap();
            *o.text_mut().unwrap() = s.into();
            ed.touch();
        };
        let mut rec = Recovery::start(root.clone());
        let file = rec
            .session
            .join(format!("{}.peekture", ed.tab().unwrap().id));
        ed.begin_text_edit(id);
        rec.tick(&ed.tabs, ed.half_done(), true);
        assert!(rec.written.is_empty(), "nothing typed yet");

        type_text(&mut ed, "Price 99");
        rec.tick(&ed.tabs, ed.half_done(), true);
        wait_for("the copy", || file.with_extension("json").exists());
        let copy = peekture_io::load(&file).unwrap();
        assert_eq!(copy.get(id).unwrap().text(), Some("Price 99"));
        assert!(ed.text_edit.is_some(), "the text box stays open");
        assert!(!ed.tab().unwrap().history.can_undo());

        type_text(&mut ed, "Price 10");
        ed.commit_text_edit();
        rec.tick(&ed.tabs, ed.half_done(), true);
        wait_for("removal", || !file.exists());
        drop(rec);
        std::fs::remove_dir_all(&root).ok();
    }

    /// Ended without the Editor's own exit (macOS at log-out): the unsaved
    /// captures stay for the next start instead of going with the session.
    #[test]
    fn an_exit_nobody_confirmed_keeps_the_unsaved_captures() {
        let root =
            std::env::temp_dir().join(format!("peekture-unconfirmed-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone());
        let tabs = vec![tab(6)];
        rec.tick(&tabs, None, false);
        rec.end_unconfirmed(&tabs, None);
        let next = Recovery::start(root.clone());
        let found = next.find();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(peekture_io::load(&found[0].file).unwrap().width(), 6);
        drop(next);
        std::fs::remove_dir_all(&root).ok();
    }
}
