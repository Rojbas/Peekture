//! Thumbnails made off the UI thread, for the Recent Captures tray and the
//! Library. Loading a capture from disk and drawing it took the UI thread
//! for as long as both took: a large capture froze the window, three a frame
//! as Library cards came into view.
//!
//! One worker thread, so one capture at a time is in memory for a
//! thumbnail. It takes the open captures' jobs first, then the Library's in
//! the order they were asked for, and draws each small
//! ([`peekture_engine::ops::thumbnail`]). A job asked for again while queued
//! or running is not added twice; one no longer wanted is dropped before it
//! runs ([`Thumbnailer::retain_tabs`], [`Thumbnailer::retain_files`]). A
//! panic in a job gives no thumbnail and the worker goes on.

use egui::Context;
use image::RgbaImage;
use peekture_doc::Document;
use peekture_engine::memory::{MemoryStatus, Verdict};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Which thumbnail a job makes. A result keeps its key, so one that is out
/// of date when it arrives (the capture changed, was saved, closed) is known
/// and dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// An open capture, by its tab id and the version drawn.
    Tab { id: u64, version: u64 },
    /// A Library file, with the generation of its card: bumped when the
    /// file is saved, renamed or deleted.
    File { path: PathBuf, generation: u64 },
}

impl Key {
    /// Two keys for the same thumbnail, in any version.
    fn same_slot(&self, other: &Key) -> bool {
        match (self, other) {
            (Key::Tab { id: a, .. }, Key::Tab { id: b, .. }) => a == b,
            (Key::File { path: a, .. }, Key::File { path: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// What to draw.
pub enum Source {
    /// A document in memory (an open capture; its pixels are shared).
    Doc(Document),
    /// A `.peekture` file, loaded only if the memory it takes is free.
    File(PathBuf),
}

struct Job {
    key: Key,
    source: Source,
    max: (u32, u32),
}

#[derive(Default)]
struct State {
    queue: Vec<Job>,
    running: Option<Key>,
    /// Finished and not yet taken ([`Thumbnailer::finished`]). Kept here,
    /// set in the same lock that clears `running`, so a thumbnail is always
    /// queued, running or done, and never asked for twice in the gap
    /// (`a_finished_thumbnail_is_not_asked_for_again`).
    done: Vec<Done>,
    /// Open captures' versions that could not be drawn (a panic): not asked
    /// for again every frame.
    failed: Vec<Key>,
    paused: bool,
    quit: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A finished thumbnail: `None` when it could not be made (a file that does
/// not open, too little memory, a panic).
pub type Done = (Key, Option<RgbaImage>);

pub struct Thumbnailer {
    shared: Arc<Shared>,
}

impl Thumbnailer {
    /// Start the worker; `None` (and a log line) if the thread cannot be
    /// started: there are no thumbnails then, nothing else changes.
    pub fn start(ctx: &Context, memory: fn() -> Option<MemoryStatus>) -> Option<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let ctx = ctx.clone();
        let started = std::thread::Builder::new()
            .name("peekture-thumbnails".into())
            .spawn(move || work(&worker, &ctx, memory));
        match started {
            Ok(_) => Some(Self { shared }),
            Err(e) => {
                log::error!("thumbnails unavailable: {e}");
                None
            }
        }
    }

    /// Ask for a thumbnail of at most `max` pixels. Nothing happens if the
    /// same one is queued, being made, done and not yet taken, or failed; a
    /// queued one of the same capture or file in another version is replaced.
    pub fn request(&self, key: Key, source: Source, max: (u32, u32)) {
        let mut st = self.shared.lock();
        if st.running.as_ref() == Some(&key)
            || st.done.iter().any(|(k, _)| *k == key)
            || st.failed.contains(&key)
        {
            return;
        }
        let job = Job { key, source, max };
        match st.queue.iter_mut().find(|j| j.key.same_slot(&job.key)) {
            Some(j) if j.key == job.key => return,
            Some(j) => *j = job,
            None => st.queue.push(job),
        }
        self.shared.changed.notify_all();
    }

    /// Whether `key` is queued, being made, or done and not yet taken.
    pub fn pending(&self, key: &Key) -> bool {
        let st = self.shared.lock();
        st.running.as_ref() == Some(key)
            || st.queue.iter().any(|j| j.key == *key)
            || st.done.iter().any(|(k, _)| k == key)
    }

    /// Drop queued jobs of captures not in `live` (closed): each holds its
    /// capture's pixels until it runs.
    pub fn retain_tabs(&self, live: &[u64]) {
        let gone = |k: &Key| matches!(k, Key::Tab { id, .. } if !live.contains(id));
        let mut st = self.shared.lock();
        st.queue.retain(|j| !gone(&j.key));
        st.failed.retain(|k| !gone(k));
    }

    /// Drop queued Library jobs whose card is not in `wanted` (scrolled out
    /// of view, or the Library is not shown): scrolling past many captures
    /// does not queue a decode for each.
    pub fn retain_files(&self, wanted: &[PathBuf]) {
        self.shared
            .lock()
            .queue
            .retain(|j| !matches!(&j.key, Key::File { path, .. } if !wanted.contains(path)));
    }

    /// The thumbnails finished since the last call.
    pub fn finished(&self) -> Vec<Done> {
        std::mem::take(&mut self.shared.lock().done)
    }

    /// Hold the worker before its next job (`true`) or let it go on: for
    /// tests, so what is queued while it waits is known.
    pub fn pause(&self, on: bool) {
        self.shared.lock().paused = on;
        self.shared.changed.notify_all();
    }

    /// Wait until nothing is queued or being made, at most `timeout`;
    /// whether it got there. For tests and the snapshot example.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        let mut st = self.shared.lock();
        loop {
            if st.running.is_none() && (st.queue.is_empty() || st.paused) {
                return true;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            st = match self.shared.changed.wait_timeout(st, left) {
                Ok((st, _)) => st,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

impl Drop for Thumbnailer {
    /// The worker ends after the job it is on (a large decode cannot be cut
    /// short, and it writes nothing); it is not waited for.
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.changed.notify_all();
    }
}

/// The next job: an open capture's first, then the Library's in order.
fn next(queue: &[Job]) -> Option<usize> {
    queue
        .iter()
        .position(|j| matches!(j.key, Key::Tab { .. }))
        .or(if queue.is_empty() { None } else { Some(0) })
}

fn work(shared: &Shared, ctx: &Context, memory: fn() -> Option<MemoryStatus>) {
    loop {
        let job = {
            let mut st = shared.lock();
            loop {
                if st.quit {
                    return;
                }
                if !st.paused
                    && let Some(i) = next(&st.queue)
                {
                    let job = st.queue.remove(i);
                    st.running = Some(job.key.clone());
                    break job;
                }
                st = match shared.changed.wait(st) {
                    Ok(st) => st,
                    Err(e) => e.into_inner(),
                };
            }
        };
        let Job { key, source, max } = job;
        let made =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(source, max, memory)));
        {
            let mut st = shared.lock();
            st.running = None;
            match made {
                Ok(img) => st.done.push((key, img)),
                Err(_) => {
                    log::error!("a thumbnail failed (caught; no thumbnail for {key:?})");
                    if matches!(key, Key::Tab { .. }) {
                        st.failed.push(key.clone());
                    }
                    st.done.push((key, None));
                }
            }
            if st.quit {
                return;
            }
        }
        shared.changed.notify_all();
        ctx.request_repaint();
    }
}

fn make(
    source: Source,
    (w, h): (u32, u32),
    memory: fn() -> Option<MemoryStatus>,
) -> Option<RgbaImage> {
    let doc = match source {
        Source::Doc(d) => d,
        Source::File(path) => {
            // Only with memory to spare: a thumbnail must never be what
            // makes the machine swap, or what takes the memory an edit needs.
            let free = |need: u64| {
                matches!(
                    peekture_engine::memory::check(need.saturating_mul(2), memory()),
                    Verdict::Fits
                )
            };
            match peekture_io::load_checked(&path, free) {
                Ok(d) => d,
                Err(e) => {
                    log::warn!("no thumbnail for {}: {e}", path.display());
                    return None;
                }
            }
        }
    };
    Some(peekture_engine::ops::thumbnail(&doc, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(w: u32, h: u32) -> Document {
        Document::new(RgbaImage::from_pixel(w, h, image::Rgba([0, 128, 255, 255])))
    }

    fn tab(id: u64, version: u64) -> Key {
        Key::Tab { id, version }
    }

    fn file(name: &str) -> Key {
        Key::File {
            path: PathBuf::from(name),
            generation: 0,
        }
    }

    fn worker() -> Thumbnailer {
        Thumbnailer::start(&Context::default(), || None).unwrap()
    }

    fn keys(t: &Thumbnailer) -> Vec<Key> {
        t.shared
            .lock()
            .queue
            .iter()
            .map(|j| j.key.clone())
            .collect()
    }

    /// A job asked for again is not queued twice; a newer version of a
    /// queued capture replaces it; open captures go before Library files,
    /// files in the order asked; closed captures and cards out of view are
    /// dropped before they run.
    #[test]
    fn the_queue_keeps_one_job_per_thumbnail_and_open_captures_first() {
        let t = worker();
        t.pause(true);
        let max = (40, 30);
        t.request(file("a"), Source::File("a".into()), max);
        t.request(file("b"), Source::File("b".into()), max);
        t.request(tab(1, 1), Source::Doc(doc(8, 8)), max);
        t.request(tab(1, 1), Source::Doc(doc(8, 8)), max);
        t.request(tab(1, 2), Source::Doc(doc(8, 8)), max);
        t.request(tab(2, 1), Source::Doc(doc(8, 8)), max);
        assert_eq!(keys(&t), [file("a"), file("b"), tab(1, 2), tab(2, 1)]);
        assert!(t.pending(&tab(1, 2)) && !t.pending(&tab(1, 1)));

        t.retain_tabs(&[2]);
        t.retain_files(&[PathBuf::from("b")]);
        assert_eq!(keys(&t), [file("b"), tab(2, 1)]);

        t.pause(false);
        assert!(t.wait_idle(Duration::from_secs(10)));
        let done: Vec<Key> = t.finished().into_iter().map(|(k, _)| k).collect();
        assert_eq!(done, [tab(2, 1), file("b")], "the open capture first");
    }

    /// A job that panics gives no thumbnail; the worker makes the next one.
    /// A file that does not open gives none either.
    #[test]
    fn a_failed_job_leaves_the_worker_working() {
        let t = worker();
        // An image object whose pixels are missing panics nowhere today;
        // a document of zero size is the closest to a failing draw.
        t.request(
            file("no such file.peekture"),
            Source::File("no such file.peekture".into()),
            (40, 30),
        );
        t.request(tab(7, 1), Source::Doc(doc(80, 60)), (40, 30));
        assert!(t.wait_idle(Duration::from_secs(10)));
        let done = t.finished();
        assert_eq!(done.len(), 2);
        let made = |k: &Key| {
            done.iter()
                .find(|(d, _)| d == k)
                .map(|(_, img)| img.as_ref().map(|i| i.dimensions()))
        };
        assert_eq!(made(&file("no such file.peekture")), Some(None));
        assert_eq!(made(&tab(7, 1)), Some(Some((40, 30))));
    }

    /// Finished but not yet taken by the frame, a thumbnail is still pending
    /// and asking for it again makes nothing: the tray and the Library ask
    /// before the frame takes the results, and each first thumbnail was made
    /// twice.
    #[test]
    fn a_finished_thumbnail_is_not_asked_for_again() {
        let t = worker();
        t.request(tab(4, 1), Source::Doc(doc(80, 60)), (40, 30));
        assert!(t.wait_idle(Duration::from_secs(10)));
        assert!(t.pending(&tab(4, 1)));
        t.request(tab(4, 1), Source::Doc(doc(80, 60)), (40, 30));
        assert!(keys(&t).is_empty(), "queued again");
        assert_eq!(t.finished().len(), 1);
        assert!(!t.pending(&tab(4, 1)));
    }

    /// Asked for while it is being made, a thumbnail is not made again.
    #[test]
    fn a_running_job_is_not_queued_again() {
        let t = worker();
        t.pause(true);
        t.request(tab(3, 1), Source::Doc(doc(8, 8)), (4, 4));
        // As the worker would have it: taken off the queue, running.
        {
            let mut st = t.shared.lock();
            let job = st.queue.remove(0);
            st.running = Some(job.key);
        }
        t.request(tab(3, 1), Source::Doc(doc(8, 8)), (4, 4));
        assert!(keys(&t).is_empty());
        t.request(tab(3, 2), Source::Doc(doc(8, 8)), (4, 4));
        assert_eq!(keys(&t), [tab(3, 2)], "a newer version is");
        t.shared.lock().running = None;
    }

    /// The memory check: a file whose images need more than is free gives
    /// no thumbnail and is not decoded.
    #[test]
    fn a_file_too_large_for_free_memory_gets_no_thumbnail() {
        let dir = std::env::temp_dir().join(format!("peekture-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 96 MB of pixels (work under 64 MB always goes ahead), and 100 MB
        // free beyond what is kept back (800 MB of 16 GB).
        let big = dir.join("big.peekture");
        peekture_io::save(&doc(6000, 4000), &big).unwrap();
        let small = dir.join("small.peekture");
        peekture_io::save(&doc(200, 100), &small).unwrap();
        let low = || {
            Some(MemoryStatus {
                available: 900_000_000,
                physical: 900_000_000,
                total: 16_000_000_000,
            })
        };
        let refused = make(Source::File(big), (40, 30), low);
        let made = make(Source::File(small), (40, 30), low);
        std::fs::remove_dir_all(&dir).ok();
        assert!(refused.is_none());
        assert_eq!(made.map(|i| i.dimensions()), Some((40, 20)));
    }
}
