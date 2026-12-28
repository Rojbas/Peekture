//! Crash recovery: every few seconds each capture with unsaved changes (text
//! still being typed included) is written to
//! `<data>/recovery/<session>/<tab id>.peekture`, next to a small JSON file
//! naming where it came from. A clean exit ([`Recovery::finish`]) removes the
//! session folder; one left behind by any other end is offered by File ▸
//! Recover….
//!
//! A worker thread does the writing (encoding a large capture takes a while).
//! The Editor holds a lock on its data folder (`instance.rs`), so every other
//! session there has ended. Only one started without the lock says so
//! ([`UNLOCKED`]) and touches `alive` regularly, so a second Peekture running
//! at the same time never takes its files for a crashed one's.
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
/// A session not marked alive for this long ended without cleaning up: asked
/// where the Editor's lock does not tell ([`Recovery::stale_sessions`]).
const STALE: Duration = Duration::from_secs(120);
const ALIVE: &str = "alive";
/// The session's Editor runs without the lock on the data folder: another one
/// that has the lock may run beside it.
const UNLOCKED: &str = "unlocked";
/// The longest wait before a copy that could not be written is tried again.
const RETRY_AT_MOST: Duration = Duration::from_secs(160);
/// Written when Windows ended the session: the program ends right after,
/// so its captures are offered at the next start, however recently it was
/// marked alive.
const ENDED: &str = "ended";
/// The extension of the mark next to a copy that could not be reopened.
const FAILED: &str = "failed";

/// What a recovery file was.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Meta {
    title: String,
    /// The file the capture belonged to, if any.
    path: Option<PathBuf>,
    /// When it was written, for the list ("2026-10-23 14:05").
    saved: String,
    /// That file as the capture knows it ([`Tab::stamp`]).
    #[serde(default)]
    stamp: Option<Stamp>,
}

/// How [`Meta::saved`] is written to the file.
const SAVED: &str = "%Y-%m-%d %H:%M";

/// A [`Meta::saved`] for the user.
pub fn saved_at(saved: &str, dates: &crate::dates::Dates) -> String {
    let at = jiff::civil::DateTime::strptime(SAVED, saved);
    at.map_or_else(|_| saved.to_owned(), |at| dates.date_and_time(at))
}

impl Meta {
    /// Of a copy of `t` as it is now. The file is not asked: on a network
    /// drive out of reach that takes many seconds, in every one of which the
    /// window hangs or Windows may end the program.
    fn of(t: &Tab) -> Self {
        Meta {
            title: t.title(),
            stamp: t.stamp,
            path: t.path.clone(),
            saved: peekture_library::time::now().strftime(SAVED).to_string(),
        }
    }
}

/// A file's time and size, to see whether it was written since. Compared for
/// being equal, not older or newer, so neither a clock set back nor two saves
/// in one tick of a coarse one matter much.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// Nanoseconds since 1970.
    modified: u64,
    len: u64,
}

impl Stamp {
    /// `None` when the file cannot be asked. Asks the disk: only where the file
    /// is read or written anyway.
    pub fn of(file: &Path) -> Option<Self> {
        Self::ask(file).ok()
    }

    fn ask(file: &Path) -> std::io::Result<Self> {
        let m = std::fs::metadata(file)?;
        let since = m
            .modified()?
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(std::io::Error::other)?;
        Ok(Self {
            modified: u64::try_from(since.as_nanos()).map_err(std::io::Error::other)?,
            len: m.len(),
        })
    }
}

/// A capture left behind by a session that did not close properly.
#[derive(Clone, Debug)]
pub struct Recovered {
    pub file: PathBuf,
    pub title: String,
    pub path: Option<PathBuf>,
    pub saved: String,
    /// It was tried before and could not be reopened ([`Recovery::trying`]).
    pub failed: bool,
    /// When the copy was written.
    pub time: Option<SystemTime>,
    pub stamp: Option<Stamp>,
}

impl Recovered {
    /// Whether its file may hold something the copy does not know of: it was
    /// written since the capture was read from it or saved there, or cannot be
    /// asked. Saving the copy there would lose that
    /// (`a_file_saved_after_the_copy_is_not_overwritten`). A file only touched
    /// (a sync client) counts too, and one with no stamp noted.
    pub fn file_changed(&self) -> bool {
        let Some(path) = &self.path else { return false };
        match Stamp::ask(path) {
            Ok(now) => self.stamp != Some(now),
            // Deleted or renamed: nothing to overwrite. Without its folder
            // it may only be out of reach (a drive not connected).
            Err(e) => {
                e.kind() != std::io::ErrorKind::NotFound || !path.parent().is_some_and(Path::is_dir)
            }
        }
    }
}

enum Job {
    /// Bring capture `id`'s files to what is wanted now ([`Shared::wanted`]).
    Capture(u64),
    /// Delete an old session's copy ([`forget`]).
    Forget(PathBuf),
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

/// A capture with unsaved changes as it is now: version, document and what
/// its copy says of it.
type Unsaved = (u64, Box<Document>, Meta);

/// The paths in a folder, each or all of them possibly not readable.
type Listed = std::io::Result<Vec<std::io::Result<PathBuf>>>;

fn list(dir: &Path) -> Listed {
    Ok(std::fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect())
}

/// A capture whose newest copy could not be written.
struct Failure {
    version: u64,
    /// How often in a row.
    times: u32,
    /// Not tried again before.
    again: Instant,
}

/// How long after the `times`th failure in a row a copy is tried again: longer
/// each time, as a full disk rarely frees up in seconds and each try encodes
/// the capture.
fn retry_after(times: u32) -> Duration {
    let factor = 1_u32.checked_shl(times.saturating_sub(1));
    INTERVAL
        .saturating_mul(factor.unwrap_or(u32::MAX))
        .min(RETRY_AT_MOST)
}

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
    /// Tab id → its copy that could not be written, to be tried again.
    failures: Mutex<HashMap<u64, Failure>>,
    /// Tab id → the old session's copy it was reopened from, until that is not
    /// needed any more ([`let_go`]).
    old: Mutex<HashMap<u64, PathBuf>>,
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
    /// This Editor has the lock on the data folder ([`Self::stale_sessions`]).
    locked: bool,
    shared: Arc<Shared>,
    /// Tab id → document version on disk.
    written: HashMap<u64, u64>,
    last: Option<Instant>,
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
    /// [`list`]; tests have one that fails.
    list: fn(&Path) -> Listed,
}

impl Recovery {
    /// Start a session below `root` (`<data>/recovery`). `locked`: this Editor
    /// has the lock on the data folder and keeps it while it runs.
    pub fn start(root: PathBuf, locked: bool) -> Self {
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
            .spawn(move || work(&dir, locked, &rx, &for_worker))
            .map_err(|e| log::warn!("crash recovery is off: {e}"))
            .ok();
        Self {
            root,
            session,
            locked,
            shared,
            written: HashMap::new(),
            last: None,
            jobs: worker.is_some().then_some(tx),
            worker,
            list,
        }
    }

    /// Captures from sessions that ended without cleaning up, oldest first.
    /// Empty leftover folders are removed, but none that could not be read
    /// whole: there may be a copy in it (`a_folder_not_read_whole_is_kept`).
    pub fn find(&self) -> Vec<Recovered> {
        let mut found = Vec::new();
        for dir in self.stale_sessions() {
            let before = found.len();
            let entries = match (self.list)(&dir) {
                Ok(entries) => entries,
                Err(e) => {
                    log::warn!("reading {} failed: {e}", dir.display());
                    continue;
                }
            };
            let whole = entries.iter().all(|e| e.is_ok());
            for file in entries.into_iter().flatten() {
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
                    stamp: None,
                });
                found.push(Recovered {
                    failed: file.with_extension(FAILED).exists(),
                    time: std::fs::metadata(&file).and_then(|m| m.modified()).ok(),
                    file,
                    title: meta.title,
                    path: meta.path,
                    saved: meta.saved,
                    stamp: meta.stamp,
                });
            }
            if whole && found.len() == before {
                std::fs::remove_dir_all(&dir).ok();
            }
        }
        found.sort_by_key(|r| r.time);
        found
    }

    /// The other sessions that have ended. With the lock those are all but one
    /// that runs without it: an Editor started again a moment after a crash
    /// offered nothing, as the crashed session still looked alive
    /// (`a_crash_a_moment_ago_is_offered_at_once`).
    fn stale_sessions(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|d| d.is_dir() && *d != self.session)
            .filter(|d| {
                if d.join(ENDED).exists() || (self.locked && !d.join(UNLOCKED).exists()) {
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
                    let u = (t.version, Box::new(t.doc.clone()), Meta::of(t));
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
            // Tried again when writing it failed
            // (`a_copy_that_could_not_be_written_is_tried_again`).
            let again = lock(&self.shared.failures)
                .get(&t.id)
                .is_some_and(|f| f.version == t.version && (now || f.again <= Instant::now()));
            if self.written.get(&t.id) == Some(&t.version) && !again {
                continue;
            }
            let wanted = Wanted::Written {
                version: t.version,
                doc: Box::new(t.doc.clone()),
                meta: Meta::of(t),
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

    /// How long until [`Self::tick`] has something to do though nothing happens
    /// in the window, which draws no frame then: a copy not on disk yet, or one
    /// not needed any more. That one stayed while the window was idle, and a
    /// crash offered it again (`an_outdated_copy_goes_in_an_idle_window`).
    pub fn next_tick(&self, tabs: &[Tab], editing: Option<u64>) -> Option<Duration> {
        self.jobs.as_ref()?;
        let (on_disk, failures) = (lock(&self.shared.on_disk), lock(&self.shared.failures));
        let now = Instant::now();
        let interval = self
            .last
            .map_or(INTERVAL, |t| INTERVAL.saturating_sub(t.elapsed()));
        let needed = |id: &u64| tabs.iter().any(|t| t.id == *id && needs_copy(t, editing));
        let outdated = !self.written.keys().all(needed);
        tabs.iter()
            .filter(|t| needs_copy(t, editing) && on_disk.get(&t.id) != Some(&t.version))
            .map(|t| {
                let again = failures.get(&t.id).filter(|f| f.version == t.version);
                let again = again.map(|f| f.again.saturating_duration_since(now));
                interval.max(again.unwrap_or_default())
            })
            .chain(outdated.then_some(interval))
            .min()
            // Not at once: no copy is made during an eraser stroke.
            .map(|wait| wait.max(Duration::from_secs(1)))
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

    /// Remove the old copy `r`, which is not wanted.
    pub fn forget(&self, r: &Recovered) {
        if !self.is_old_copy(r) {
            return;
        }
        match &self.jobs {
            Some(jobs) => {
                jobs.send(Job::Forget(r.file.clone())).ok();
            }
            None => forget(&r.file),
        }
    }

    /// `r` is about to be reopened. Until [`Self::reopened`] it counts as one
    /// that cannot be: it stays for File ▸ Recover…, but the next starts do not
    /// ask about it, also when trying it ends the program.
    pub fn trying(&self, r: &mut Recovered) {
        r.failed = true;
        if self.is_old_copy(r) {
            std::fs::write(r.file.with_extension(FAILED), b"").ok();
        }
    }

    /// Tab `id` was opened from `r`. Its old copy goes once the tab has a new
    /// one, is saved or closed, or the program ends cleanly. Before that it is
    /// the only one (the disk may be full), and a crash leaves it for the next
    /// start (`an_old_copy_stays_until_it_is_not_needed`).
    pub fn reopened(&self, r: &Recovered, id: u64) {
        if self.is_old_copy(r) {
            std::fs::remove_file(r.file.with_extension(FAILED)).ok();
            lock(&self.shared.old).insert(id, r.file.clone());
        }
    }

    /// Whether `r` lies in the folder of another session.
    fn is_old_copy(&self, r: &Recovered) -> bool {
        let dir = r.file.parent();
        dir.is_some_and(|d| d.parent() == Some(&self.root) && d != self.session)
    }

    /// The program ends without the Editor's own exit (macOS ends it so at
    /// log-out and shutdown): write what is queued, then what is newer
    /// ([`Self::at_session_end`]), and keep the files for the next start.
    pub fn end_unconfirmed(mut self, tabs: &[Tab], editing: Option<u64>) {
        self.tick(tabs, editing, false);
        self.stop();
        (self.at_session_end())();
    }

    /// A clean exit: nothing to recover from this session. Only this deletes
    /// the copies; dropped in any other way (a panic outside the guards of the
    /// UI unwinds through the app) they stay for the next start
    /// (`only_a_clean_exit_deletes_the_copies`).
    pub fn finish(mut self) {
        self.stop();
        std::fs::remove_dir_all(&self.session).ok();
        for file in lock(&self.shared.old).values() {
            forget(file);
        }
    }

    /// Have the worker do what is queued, and end it.
    fn stop(&mut self) {
        self.jobs = None;
        if let Some(w) = self.worker.take() {
            w.join().ok();
        }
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
            let mut unsaved: Vec<(u64, Unsaved)> = {
                let on_disk = lock(&shared.on_disk);
                lock(&shared.unsaved)
                    .iter()
                    .filter(|(id, u)| on_disk.get(id) != Some(&u.0))
                    .map(|(id, u)| (*id, u.clone()))
                    .collect()
            };
            // Windows may not wait for all of them: first those that are in no
            // file at all.
            unsaved.sort_by_key(|(id, (_, _, meta))| (meta.path.is_some(), *id));
            for (id, (version, doc, meta)) in unsaved {
                if write(&session, id, &doc, &meta) {
                    lock(&shared.on_disk).insert(id, version);
                }
            }
            // A tab reopened and not written now either keeps its old copy.
            let done: Vec<u64> = {
                let (unsaved, on_disk) = (lock(&shared.unsaved), lock(&shared.on_disk));
                lock(&shared.old)
                    .keys()
                    .filter(|id| on_disk.contains_key(id) || !unsaved.contains_key(id))
                    .copied()
                    .collect()
            };
            for id in done {
                let_go(&shared, id);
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
    /// Not a clean exit ([`Recovery::finish`]): the files stay.
    fn drop(&mut self) {
        self.stop();
    }
}

/// Have capture `id`'s files brought to `wanted`, in place of what still waits
/// for it; false when the worker is gone.
fn want(jobs: &Sender<Job>, shared: &Shared, id: u64, wanted: Wanted) -> bool {
    let waiting = lock(&shared.wanted).insert(id, wanted).is_some();
    waiting || jobs.send(Job::Capture(id)).is_ok()
}

fn work(session: &Path, locked: bool, jobs: &Receiver<Job>, shared: &Shared) {
    let alive = || {
        if std::fs::create_dir_all(session).is_ok() {
            if !locked {
                std::fs::write(session.join(UNLOCKED), b"").ok();
            }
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
                        lock(&shared.failures).remove(&id);
                        let_go(shared, id);
                    } else {
                        let mut failures = lock(&shared.failures);
                        let times = failures.get(&id).map_or(0, |f| f.times).saturating_add(1);
                        let again = Instant::now() + retry_after(times);
                        let f = Failure {
                            version,
                            times,
                            again,
                        };
                        failures.insert(id, f);
                    }
                }
                Some(Wanted::Removed) => {
                    // Forgotten too: needed again as it was, it is written again.
                    lock(&shared.on_disk).remove(&id);
                    lock(&shared.failures).remove(&id);
                    remove(session, id);
                    // Saved or closed: opened again, the old copy would take
                    // the place of newer work.
                    let_go(shared, id);
                }
                None => {}
            }
        }
        Job::Forget(file) => forget(&file),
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

/// Tab `id` does not need the old copy it was reopened from any more, if any.
fn let_go(shared: &Shared, id: u64) {
    let file = lock(&shared.old).remove(&id);
    if let Some(file) = file {
        forget(&file);
    }
}

/// Delete an old session's copy, and its folder with the last one. One that
/// cannot be deleted keeps its description: it is offered again.
fn forget(file: &Path) {
    if let Err(e) = std::fs::remove_file(file)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("removing {} failed: {e}", file.display());
        return;
    }
    std::fs::remove_file(file.with_extension("json")).ok();
    std::fs::remove_file(file.with_extension(FAILED)).ok();
    let Some(dir) = file.parent() else { return };
    let empty = std::fs::read_dir(dir)
        .is_ok_and(|mut d| d.all(|e| e.is_ok_and(|e| !peekture_io::is_peekture(&e.path()))));
    if empty {
        std::fs::remove_dir_all(dir).ok();
    }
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
        let mut crashed = Recovery::start(root.clone(), false);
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
        let next = Recovery::start(root.clone(), false);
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

        next.forget(&found[0]);
        wait_for("old session removed", || !dir.exists());
        let session = next.session.clone();
        next.finish();
        assert!(!session.exists());
        std::fs::remove_dir_all(&root).ok();
    }

    /// Started again right after a crash, the Editor offered nothing and its
    /// menu said it had closed properly: the crashed session was marked alive
    /// less than two minutes before. With the lock it has ended, unless it ran
    /// without the lock itself.
    #[test]
    fn a_crash_a_moment_ago_is_offered_at_once() {
        let root = std::env::temp_dir().join(format!("peekture-moment-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let session = |locked: bool, w: u32| {
            let mut rec = Recovery::start(root.clone(), locked);
            let tabs = [tab(w)];
            rec.tick(&tabs, None, true);
            assert!(rec.has_copy(&tabs[0]));
            rec
        };
        let widths = |rec: &Recovery| -> Vec<u32> {
            let widths = rec.find().into_iter();
            widths
                .map(|r| peekture_io::load(&r.file).unwrap().width())
                .collect()
        };
        std::mem::forget(session(true, 5));
        let beside = session(false, 6);
        assert_eq!(widths(&beside), [0; 0], "it may still run");
        let next = session(true, 7);
        assert_eq!(widths(&next), [5], "not its own, nor one beside it");
        beside.finish();
        // Twice in a row: nothing was recovered in between.
        std::mem::forget(next);
        let mut found = widths(&Recovery::start(root.clone(), true));
        found.sort();
        assert_eq!(found, [5, 7]);
        std::fs::remove_dir_all(&root).ok();
    }

    /// The copy goes on with its file only when nothing was written there since
    /// it was made; it was, always, and the next autosave overwrote newer work.
    #[test]
    fn a_copy_knows_whether_its_file_was_saved_since() {
        let root = std::env::temp_dir().join(format!("peekture-since-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let shots = root.join("shots");
        std::fs::create_dir_all(&shots).unwrap();
        let file = shots.join("a.peekture");
        let touch = |file: &Path, back: u64| {
            let time = SystemTime::now() - Duration::from_secs(back);
            let f = std::fs::File::options().write(true).open(file).unwrap();
            f.set_modified(time).unwrap();
        };
        // The session saves the file itself, and is edited again at once.
        std::fs::write(&file, b"saved").unwrap();
        let saved = Stamp::of(&file);
        let mut rec = Recovery::start(root.join("recovery"), true);
        let mut t = tab(5);
        (t.path, t.stamp) = (Some(file.clone()), saved);
        let tabs = [t];
        rec.tick(&tabs, None, true);
        assert!(rec.has_copy(&tabs[0]));
        std::mem::forget(rec);
        let next = Recovery::start(root.join("recovery"), true);
        let found = next.find().remove(0);
        assert!(!found.file_changed(), "saved just before the copy");

        // Written by someone else before the copy: the capture does not know
        // of it, so neither may the copy, made by the timer or at the end.
        for end in [false, true] {
            touch(&file, 7200);
            let mut rec = Recovery::start(root.join("other"), true);
            rec.tick(&tabs, None, false);
            assert!(rec.has_copy(&tabs[0]));
            if end {
                lock(&rec.shared.on_disk).clear();
                touch(&file, 9000);
                (rec.at_session_end())();
            }
            std::mem::forget(rec);
            let next = Recovery::start(root.join("other"), true);
            let theirs = next.find().remove(0);
            assert_eq!(theirs.stamp, saved);
            assert!(theirs.file_changed());
            next.forget(&theirs);
        }

        // An older time too: a clock set back, or a file put back.
        for back in [0, 3600] {
            touch(&file, back);
            assert!(found.file_changed(), "{back}");
        }
        std::fs::remove_file(&file).unwrap();
        assert!(!found.file_changed(), "nothing to overwrite");
        std::fs::remove_dir(&shots).unwrap();
        assert!(found.file_changed(), "a drive not connected");

        // No stamp noted (a copy of an older version): unsure.
        std::fs::create_dir(&shots).unwrap();
        std::fs::write(&file, b"saved").unwrap();
        let json = serde_json::json!({ "title": "a", "path": file, "saved": "" });
        std::fs::write(found.file.with_extension("json"), json.to_string()).unwrap();
        let old = next.find().remove(0);
        assert!(old.stamp.is_none() && old.path.is_some());
        touch(&file, 3600);
        assert!(old.file_changed());
        drop(next);
        std::fs::remove_dir_all(&root).ok();
    }

    /// A copy that could not be written (a full disk) waited for the next
    /// change of the capture. It is tried again, less and less often, also
    /// while nothing happens in the window.
    #[test]
    fn a_copy_that_could_not_be_written_is_tried_again() {
        let root = std::env::temp_dir().join(format!("peekture-retry-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone(), true);
        wait_for("the session's folder", || rec.session.join(ALIVE).exists());
        // No folder can be made where a file is.
        std::fs::remove_dir_all(&rec.session).unwrap();
        std::fs::write(&rec.session, b"").unwrap();
        let tabs = [tab(5)];
        let times = |rec: &Recovery| lock(&rec.shared.failures).get(&tabs[0].id).map(|f| f.times);
        // As a frame drawn after the interval.
        let later = |rec: &mut Recovery| {
            rec.last = None;
            rec.tick(&tabs, None, false);
            rec.has_copy(&tabs[0])
        };
        assert!(!later(&mut rec));
        assert_eq!(times(&rec), Some(1));
        assert!(rec.next_tick(&tabs, None).is_some(), "a frame is asked for");
        assert!(!later(&mut rec));
        assert_eq!(times(&rec), Some(1), "not yet");
        let due = |rec: &Recovery| {
            lock(&rec.shared.failures)
                .get_mut(&tabs[0].id)
                .unwrap()
                .again = Instant::now();
        };
        due(&rec);
        assert!(!later(&mut rec));
        assert_eq!(times(&rec), Some(2));
        std::fs::remove_file(&rec.session).unwrap();
        due(&rec);
        assert!(later(&mut rec), "there is room again");
        assert_eq!((times(&rec), rec.next_tick(&tabs, None)), (None, None));

        let waits = [1, 2, 3, 4, 5, 40, u32::MAX].map(|n| retry_after(n).as_secs());
        assert_eq!(waits, [20, 40, 80, 160, 160, 160, 160]);
        drop(rec);
        std::fs::remove_dir_all(&root).ok();
    }

    /// A panic outside the guards of the UI drops the app while it unwinds. That
    /// counted as a clean exit and deleted every copy, the old ones of
    /// reopened captures too.
    #[test]
    fn only_a_clean_exit_deletes_the_copies() {
        for end in ["unwind", "drop", "finish"] {
            let root =
                std::env::temp_dir().join(format!("peekture-{end}-copies-{}", std::process::id()));
            std::fs::remove_dir_all(&root).ok();
            let old = root.join("1-1");
            std::fs::create_dir_all(&old).unwrap();
            peekture_io::save(&tab(5).doc, &old.join("1.peekture")).unwrap();
            let mut rec = Recovery::start(root.clone(), true);
            let found = rec.find();
            rec.reopened(&found[0], u64::MAX);
            let tabs = [tab(6)];
            // Still queued when it ends.
            rec.tick(&tabs, None, true);
            match end {
                "unwind" => {
                    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _rec = rec;
                        panic!("a bug outside the guards");
                    }));
                    assert!(unwound.is_err());
                }
                "drop" => drop(rec),
                _ => rec.finish(),
            }
            let next = Recovery::start(root.clone(), true);
            let widths: Vec<u32> = next
                .find()
                .iter()
                .map(|r| peekture_io::load(&r.file).unwrap().width())
                .collect();
            let kept: &[u32] = if end == "finish" { &[] } else { &[5, 6] };
            assert_eq!(widths, kept, "{end}");
            drop(next);
            std::fs::remove_dir_all(&root).ok();
        }
    }

    /// Saved or closed, and nothing happens in the window after that: a frame
    /// is asked for that removes the copy.
    #[test]
    fn an_outdated_copy_goes_in_an_idle_window() {
        let root = std::env::temp_dir().join(format!("peekture-outdated-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone(), true);
        for closed in [false, true] {
            let mut tabs = vec![tab(5)];
            rec.tick(&tabs, None, true);
            assert!(rec.has_copy(&tabs[0]));
            assert_eq!(rec.next_tick(&tabs, None), None);
            if closed {
                tabs.clear();
            } else {
                tabs[0].mark_saved();
            }
            let wait = rec.next_tick(&tabs, None).unwrap();
            assert!(wait <= INTERVAL, "{wait:?}");
            rec.last = None;
            rec.tick(&tabs, None, false);
            assert_eq!(rec.next_tick(&tabs, None), None);
        }
        rec.finish();
        std::fs::remove_dir_all(&root).ok();
    }

    /// A session folder that could not be listed, or not all of it, looked
    /// empty and was deleted with the copies in it.
    #[test]
    fn a_folder_not_read_whole_is_kept() {
        let root = std::env::temp_dir().join(format!("peekture-unlisted-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let old = root.join("1-1");
        std::fs::create_dir_all(&old).unwrap();
        peekture_io::save(&tab(5).doc, &old.join("1.peekture")).unwrap();
        let mut rec = Recovery::start(root.clone(), true);
        rec.list = |_| Err(std::io::Error::other("the disk"));
        assert!(rec.find().is_empty() && old.exists());
        rec.list = |dir| Ok(vec![Ok(dir.join(ALIVE)), Err(std::io::Error::other("one"))]);
        assert!(rec.find().is_empty() && old.exists());
        rec.list = list;
        assert_eq!(rec.find().len(), 1);
        // Read whole and with no copy, it goes.
        std::fs::remove_file(old.join("1.peekture")).unwrap();
        assert!(rec.find().is_empty() && !old.exists());
        rec.finish();
        std::fs::remove_dir_all(&root).ok();
    }

    /// Windows may end the program before all are written: those in no file
    /// come first.
    #[test]
    fn captures_in_no_file_are_written_first_at_the_end() {
        let root = std::env::temp_dir().join(format!("peekture-first-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone(), true);
        rec.last = Some(Instant::now());
        let mut tabs: Vec<Tab> = (0..8).map(|_| tab(5)).collect();
        for t in tabs.iter_mut().take(4) {
            t.path = Some(PathBuf::from("C:/shots/b.png"));
            t.mark_unsaved();
        }
        rec.tick(&tabs, None, false);
        (rec.at_session_end())();
        let time = |t: &Tab| {
            let file = rec.session.join(format!("{}.peekture", t.id));
            std::fs::metadata(file).unwrap().modified().unwrap()
        };
        let in_file = tabs[..4].iter().map(time).min().unwrap();
        let in_none = tabs[4..].iter().map(time).max().unwrap();
        assert!(in_none <= in_file);
        drop(rec);
        std::fs::remove_dir_all(&root).ok();
    }

    /// A reopened capture whose new copy could not be written (a full disk)
    /// keeps its old one, also after a crash: Recover deleted the only copy
    /// there was. With a new one, saved, or after a clean exit the old one goes:
    /// offered again, it would take the place of newer work.
    #[test]
    fn an_old_copy_stays_until_it_is_not_needed() {
        let mut wrong = Vec::new();
        for end in ["written", "saved", "clean exit", "session end", "crash"] {
            let root = std::env::temp_dir().join(format!(
                "peekture-old-copy-{}-{}",
                end.replace(' ', "-"),
                std::process::id()
            ));
            std::fs::remove_dir_all(&root).ok();
            let old = root.join("1-1");
            for id in [1, 2] {
                std::fs::create_dir_all(&old).unwrap();
                peekture_io::save(&tab(5).doc, &old.join(format!("{id}.peekture"))).unwrap();
            }
            let mut rec = Recovery::start(root.clone(), false);
            let mut found = rec.find();
            assert_eq!(found.len(), 2);
            let mut tabs = [tab(5)];
            // No folder can be made where a file is.
            wait_for("the session's folder", || rec.session.join(ALIVE).exists());
            std::fs::remove_dir_all(&rec.session).unwrap();
            std::fs::write(&rec.session, b"").unwrap();
            let mark = found[0].file.with_extension(FAILED);
            rec.trying(&mut found[0]);
            assert!(mark.exists());
            rec.reopened(&found[0], tabs[0].id);
            assert!(!mark.exists(), "the next start asks about it");
            rec.tick(&tabs, None, true);
            assert!(!rec.has_copy(&tabs[0]));
            assert!(found[0].file.exists());

            let mut gone = true;
            match end {
                "written" => {
                    std::fs::remove_file(&rec.session).unwrap();
                    tabs[0].version += 1;
                    rec.tick(&tabs, None, true);
                    assert!(rec.has_copy(&tabs[0]));
                }
                "saved" => {
                    tabs[0].mark_saved();
                    rec.tick(&tabs, None, true);
                    assert!(!rec.has_copy(&tabs[0]));
                }
                "clean exit" => rec.finish(),
                "session end" => {
                    (rec.at_session_end())();
                    assert!(found[0].file.exists(), "still not written");
                    std::fs::remove_file(&rec.session).unwrap();
                    (rec.at_session_end())();
                    std::mem::forget(rec);
                }
                _ => {
                    std::mem::forget(rec);
                    gone = false;
                }
            }
            if found[0].file.exists() == gone {
                wrong.push(end);
            }
            assert!(found[1].file.exists(), "{end}: another one");
            std::fs::remove_dir_all(&root).ok();
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// Without its description it would be offered as "Untitled", of no file.
    #[test]
    fn a_copy_that_cannot_be_deleted_keeps_its_description() {
        let dir = std::env::temp_dir().join(format!("peekture-undeleted-{}", std::process::id()));
        // No file: it cannot be removed as one.
        let file = dir.join("1.peekture");
        std::fs::create_dir_all(&file).unwrap();
        std::fs::write(file.with_extension("json"), b"{}").unwrap();
        forget(&file);
        assert!(file.with_extension("json").exists());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, b"").unwrap();
        forget(&file);
        assert!(!dir.exists());
    }

    /// While the disk is slow, a capture's newest state waits in place of its
    /// older ones, whose pixels are let go; what is on disk afterwards is that
    /// newest state, also when the capture was saved in between, and nothing
    /// for one that ended saved.
    #[test]
    fn only_the_newest_state_of_a_capture_waits_to_be_written() {
        let root = std::env::temp_dir().join(format!("peekture-waiting-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let mut rec = Recovery::start(root.clone(), false);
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
        let mut rec = Recovery::start(root.clone(), false);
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
        let next = Recovery::start(root.clone(), false);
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
        let mut rec = Recovery::start(root.clone(), false);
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
        let mut rec = Recovery::start(root.clone(), false);
        let tabs = vec![tab(6)];
        rec.tick(&tabs, None, false);
        rec.end_unconfirmed(&tabs, None);
        let next = Recovery::start(root.clone(), false);
        let found = next.find();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(peekture_io::load(&found[0].file).unwrap().width(), 6);
        drop(next);
        std::fs::remove_dir_all(&root).ok();
    }
}
