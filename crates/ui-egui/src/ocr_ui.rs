//! Grab Text (OCR) and Smart Redact.
//!
//! Recognition runs on a background thread that owns the (slow to load)
//! [`OcrEngine`]; the UI queues jobs and picks up results each frame. The
//! worker wakes the UI with `request_repaint` only when it has something
//! to report, so nothing repaints while idle.

use crate::editor::Editor;
use crate::ocr_card::{Canvas, Card, Progress};
use crate::theme::Palette;
use egui::{Context, RichText, Ui};
use image::RgbaImage;
use peekture_doc::{Document, Object, ObjectKind, Pt, Rect, ShapeKind, Style};
use peekture_engine::{Tool, ops};
use peekture_ocr::{
    Lines, ModelDirs, OcrEngine, OcrError, RedactOptions, Redaction, Step, TextLine, Watch,
};
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

enum JobKind {
    GrabText,
    Redact(Box<Redact>),
}

/// A Smart Redact waiting for its text to be read.
struct Redact {
    /// The capture's [`crate::editor::Tab::id`], not its position: closing
    /// a tab moves the others (`a_redact_result_for_a_closed_capture_is_dropped`).
    tab: u64,
    style: Style,
    opts: RedactOptions,
    /// The document as it was read (see [`still_shows`]).
    seen: Document,
    /// Which reading this is, from 1 up to [`MAX_READINGS`].
    reading: u8,
    /// Started by `image.smartRedact`, with the panel open from then on: it
    /// stays when nothing is found.
    panel: bool,
}

/// How often Smart Redact reads an image that keeps changing meanwhile
/// before it gives up (`smart_redact_gives_up_on_an_image_that_keeps_changing`).
const MAX_READINGS: u8 = 3;

struct Job {
    kind: JobKind,
    image: RgbaImage,
    /// Document position of the image's top-left pixel.
    offset: Pt,
    /// Set by Cancel: the worker looks at it at each [`Step`].
    stop: Arc<AtomicBool>,
}

impl Job {
    /// The capture it belongs to, by tab id: the one Smart Redact is for. Grab
    /// Text has none, as its window opens whatever capture is shown (one that
    /// the Capture program sent may be closed at once).
    fn tab(&self) -> Option<u64> {
        match &self.kind {
            JobKind::GrabText => None,
            JobKind::Redact(r) => Some(r.tab),
        }
    }

    /// See [`Redact::panel`].
    fn panel(&self) -> bool {
        matches!(&self.kind, JobKind::Redact(r) if r.panel)
    }
}

/// The job the worker has.
struct Running {
    tab: Option<u64>,
    /// See [`Redact::panel`].
    panel: bool,
    stop: Arc<AtomicBool>,
    /// What it last said it is doing.
    step: Option<Step>,
}

impl Running {
    /// Cancelled, though the worker may still be at it: it stops at its next
    /// step, and what it brings is dropped.
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

enum Msg {
    Step(Step),
    Done(Job, Result<Vec<TextLine>, String>),
}

struct Worker {
    tx: Sender<Job>,
    rx: Receiver<Msg>,
}

/// OCR state kept on the [`Editor`].
pub struct OcrUi {
    /// Where the models are looked for, and downloaded to if need be.
    pub models: ModelDirs,
    /// All kinds, and the custom words last typed in the panel.
    pub redact: RedactOptions,
    worker: Option<Worker>,
    /// See [`Editor::hold_text_recognition`].
    held_back: bool,
    /// Jobs waiting to be sent to the worker, oldest first. They stay here
    /// until it is free: what it holds is lost if it panics
    /// (`a_crashed_worker_is_replaced`).
    pending: VecDeque<Job>,
    /// The job sent to the worker and not done yet: one at most.
    running: Option<Running>,
    /// Progress and results, over the canvas.
    card: Card,
    /// Where the canvas is, set each frame it is shown.
    pub canvas: Option<egui::Rect>,
    /// What the card must not cover there, the most important first.
    pub keep_clear: Vec<egui::Rect>,
    /// A Smart Redact result waiting for the edit in progress to end (see
    /// [`settle_held`]). One at most: Smart Redact does not start while busy.
    held: Option<(Job, Result<Vec<TextLine>, String>)>,
    /// Smart Redact results of captures that are not shown: each is held once
    /// its capture is. Nothing is busy with them, however long that takes
    /// (`a_redact_result_waits_for_its_capture`).
    waiting: Vec<(Job, Result<Vec<TextLine>, String>)>,
    /// What the last Smart Redact found, shown in the side panel to choose
    /// from.
    pub(crate) review: Option<crate::redact_panel::Review>,
    /// The side panel is hidden: what is found is redacted and said on the
    /// card. Set by the app each frame.
    pub panel_hidden: bool,
    /// Smart Redact has just found something: the app shows its panel, not
    /// the Effects.
    pub show_review: bool,
    /// Recognized text shown in the Grab Text window.
    result: Option<String>,
    focus_result: bool,
}

impl Default for OcrUi {
    fn default() -> Self {
        Self {
            models: ModelDirs {
                shipped: None,
                downloaded: PathBuf::from("models"),
            },
            redact: RedactOptions {
                emails: true,
                phones: true,
                cards: true,
                ips: true,
                urls: true,
                addresses: true,
                keywords: String::new(),
            },
            worker: None,
            held_back: false,
            pending: VecDeque::new(),
            running: None,
            card: Card::default(),
            canvas: None,
            keep_clear: Vec::new(),
            held: None,
            waiting: Vec::new(),
            review: None,
            panel_hidden: false,
            show_review: false,
            result: None,
            focus_result: false,
        }
    }
}

impl OcrUi {
    pub fn is_busy(&self) -> bool {
        self.tabs().next().is_some()
    }

    /// The capture ([`Job::tab`]) of each job that is not cancelled.
    fn tabs(&self) -> impl Iterator<Item = Option<u64>> {
        let running = self.running.iter().filter(|r| !r.stopped()).map(|r| r.tab);
        let held = self.held.iter().map(|(job, _)| job.tab());
        running.chain(held).chain(self.pending.iter().map(Job::tab))
    }

    /// Whether the Grab Text result window is showing.
    pub fn window_open(&self) -> bool {
        self.result.is_some()
    }
}

/// Region of the flattened document as an image, with its document offset.
fn region_image(ed: &Editor, rect: Option<Rect>) -> Option<(RgbaImage, Pt)> {
    let doc = ed.doc()?;
    let rect = rect.unwrap_or_else(|| doc.bounds());
    let (x, y, _, _) = rect.to_pixel_bounds(doc.width(), doc.height())?;
    let img = ops::copy_region(doc, rect)?;
    Some((img, Pt::new(x as f32, y as f32)))
}

/// Grab Text: recognize the text in `rect` (or the whole image).
pub fn grab_text(ed: &mut Editor, rect: Option<Rect>) {
    if ed.ocr.is_busy() {
        ed.set_status(ALREADY);
        return;
    }
    // The whole image is flattened first (two copies while converted).
    if !ed.room_for(3 * ed.image_bytes()) {
        return;
    }
    let Some((image, offset)) = region_image(ed, rect) else {
        // With a capture shown, no region means the area lies wholly on the
        // canvas outside the image: say so rather than do nothing
        // (`grab_text_outside_the_image_says_so`).
        if ed.doc().is_some() {
            ed.set_status("Grab Text: the area is outside the image");
        }
        return;
    };
    ed.ocr.card.restart();
    ed.ocr.pending.push_back(Job {
        kind: JobKind::GrabText,
        image,
        offset,
        stop: Arc::default(),
    });
}

/// Grab Text on a captured image (the Capture program's Grab Text mode):
/// queued behind any recognition already running, its text shown in the
/// Grab Text window (added to what it shows, if open).
pub fn grab_text_image(ed: &mut Editor, image: RgbaImage) {
    ed.ocr.pending.push_back(Job {
        kind: JobKind::GrabText,
        image,
        offset: Pt::new(0.0, 0.0),
        stop: Arc::default(),
    });
}

/// Smart Redact on the capture shown: queues its text to be read; the
/// result covers what `opts` finds with black boxes, the rest of their look
/// from `style`, and shows it in the side panel. Says why when it cannot start.
pub fn smart_redact(ed: &mut Editor, style: &Style, opts: RedactOptions) -> Result<(), String> {
    if !opts.any() {
        return Err("Smart Redact: choose what to look for first".into());
    }
    start(ed, style, opts, false)
}

/// The same for all kinds and the custom words of this session, with the panel
/// open while the text is read and when nothing is found.
pub fn smart_redact_in_panel(ed: &mut Editor, style: &Style) -> Result<(), String> {
    let opts = ed.ocr.redact.clone();
    start(ed, style, opts, true)
}

fn start(ed: &mut Editor, style: &Style, opts: RedactOptions, panel: bool) -> Result<(), String> {
    if ed.ocr.is_busy() {
        return Err(ALREADY.into());
    }
    // Whole boxes: an ellipse leaves the ends of the text readable
    // (`smart_redact_covers_whole_boxes`).
    let style = Style {
        shape: ShapeKind::Rectangle,
        ..style.clone()
    };
    ed.ocr.card.restart();
    read_to_redact(ed, style, opts, 1, panel)?;
    // What the last one redacted stays; a result that still waits for this
    // capture is replaced by the new one.
    ed.ocr.review = None;
    let tab = ed.tab().map(|t| t.id);
    ed.ocr.waiting.retain(|(job, _)| job.tab() != tab);
    Ok(())
}

/// Said when a run cannot start because of another one.
pub const ALREADY: &str = "Text recognition is already running";

/// Whether the side panel shows that the text of the capture shown is being
/// read: not with another tool picked meanwhile, whose properties are there.
pub(crate) fn is_reading(ed: &Editor) -> bool {
    let Some(tab) = ed.tab().map(|t| t.id).filter(|_| ed.tool == Tool::Blur) else {
        return false;
    };
    let ocr = &ed.ocr;
    let running = ocr.running.iter().filter(|r| r.panel && !r.stopped());
    // One that waited for its capture is applied within this frame.
    let read = ocr.held.iter().chain(&ocr.waiting).map(|(job, _)| job);
    let jobs = ocr.pending.iter().chain(read).filter(|job| job.panel());
    running
        .map(|r| r.tab)
        .chain(jobs.map(Job::tab))
        .any(|t| t == Some(tab))
}

/// Queues the text of the capture shown to be read for Smart Redact, for the
/// `reading`th time. Says why when it cannot.
fn read_to_redact(
    ed: &mut Editor,
    style: Style,
    opts: RedactOptions,
    reading: u8,
    panel: bool,
) -> Result<(), String> {
    // The whole image is flattened first (two copies while converted).
    if !ed.room_for(3 * ed.image_bytes()) {
        return Err(ed
            .status
            .as_ref()
            .map_or_else(|| "Not enough memory".into(), |(s, _)| s.clone()));
    }
    let (Some((tab, seen)), Some((image, offset))) = (
        ed.tab().map(|t| (t.id, t.doc.clone())),
        region_image(ed, None),
    ) else {
        return Err("No image is open.".into());
    };
    ed.ocr.pending.push_back(Job {
        kind: JobKind::Redact(Box::new(Redact {
            tab,
            style,
            opts,
            seen,
            reading,
            panel,
        })),
        image,
        offset,
        stop: Arc::default(),
    });
    Ok(())
}

/// Whether the text read in `seen` is still where it was in `now`: the same
/// pixels, and every object as it was, in the same order. A moved or removed
/// object may have carried or covered text. Objects drawn since count for
/// nothing, or a user who goes on annotating would never get a result
/// (`an_annotation_does_not_read_the_image_again`), except those that show
/// pixels of their own: a pasted image, a magnifier. One that makes the canvas
/// larger, if only by its shadow, has the image read again. Nor does the text
/// box `typing` count: it may be typed in for as long as readings are made
/// (`typing_does_not_read_the_image_again`).
fn still_shows(seen: &Document, now: &Document, typing: Option<u64>) -> bool {
    let read = |o: &&Object| Some(o.id) != typing;
    let mut left = seen.objects.iter().filter(read).peekable();
    for o in now.objects.iter().filter(read) {
        let as_read = left.next_if(|s| *s == o).is_some();
        match o.kind {
            ObjectKind::Image { .. } | ObjectKind::Magnify { .. } if !as_read => return false,
            _ => {}
        }
    }
    // Pixels by value: undo may bring back a copy.
    left.next().is_none() && (Arc::ptr_eq(&seen.base, &now.base) || *seen.base == *now.base)
}

/// The worker's end of the channel to the UI.
struct Answers {
    /// `None` only while dropped.
    tx: Option<Sender<Msg>>,
    ctx: Context,
}

impl Answers {
    fn send(&self, m: Msg) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(m);
        }
        self.ctx.request_repaint();
    }
}

/// A worker that panicked wakes the UI too, once its channel is closed: `show`
/// sees that only when a frame is drawn.
impl Drop for Answers {
    fn drop(&mut self) {
        self.tx = None;
        self.ctx.request_repaint();
    }
}

fn spawn_worker(ctx: &Context, ocr: &OcrUi) -> std::io::Result<Worker> {
    // A test never reads, let alone downloads, by accident: its runs go on
    // until it ends them.
    if cfg!(test) || ocr.held_back {
        return spawn(ctx, |jobs, _| jobs.into_iter().for_each(drop));
    }
    let models = ocr.models.clone();
    spawn(ctx, move |jobs, answers| recognize(&models, jobs, answers))
}

/// A thread that does `work` with the jobs it is sent.
fn spawn(
    ctx: &Context,
    work: impl FnOnce(Receiver<Job>, &Answers) + Send + 'static,
) -> std::io::Result<Worker> {
    let (job_tx, job_rx) = channel::<Job>();
    let (msg_tx, msg_rx) = channel::<Msg>();
    let answers = Answers {
        tx: Some(msg_tx),
        ctx: ctx.clone(),
    };
    std::thread::Builder::new()
        .name("peekture-ocr".into())
        .spawn(move || work(job_rx, &answers))?;
    Ok(Worker {
        tx: job_tx,
        rx: msg_rx,
    })
}

/// The worker: reads the text of each job until the UI is gone.
fn recognize(models: &ModelDirs, jobs: Receiver<Job>, answers: &Answers) {
    let mut engine: Option<OcrEngine> = None;
    for job in jobs {
        let mut last = None;
        let read = read(&mut engine, models, &job, &mut |step| {
            if job.stop.load(Ordering::Relaxed) {
                return ControlFlow::Break(());
            }
            if last.replace(step) != Some(step) {
                answers.send(Msg::Step(step));
            }
            ControlFlow::Continue(())
        });
        if let Err(e) = &read
            && !matches!(e, OcrError::Cancelled)
        {
            log::error!("text recognition: {e}");
        }
        answers.send(Msg::Done(job, read.map_err(|e| failure(&e))));
    }
}

/// What the user is told of `e`; the log has the rest.
fn failure(e: &OcrError) -> String {
    match e {
        OcrError::Download { .. } => {
            "Could not download the text recognition. Check the internet connection.".into()
        }
        e => format!("Text recognition failed: {e}"),
    }
}

/// The text of `job`, loading the engine if there is none yet.
fn read(
    engine: &mut Option<OcrEngine>,
    models: &ModelDirs,
    job: &Job,
    watch: &mut Watch,
) -> peekture_ocr::Result<Vec<TextLine>> {
    let engine = match engine {
        Some(e) => e,
        None => engine.insert(OcrEngine::load_watched(models, watch)?),
    };
    engine.recognize_watched(&job.image, lines_for(&job.kind), watch)
}

/// What `kind` gets to see: Smart Redact also the lines that are too uncertain
/// to show, as sensitive text missed stays readable.
fn lines_for(kind: &JobKind) -> Lines {
    match kind {
        JobKind::GrabText => Lines::Certain,
        JobKind::Redact(_) => Lines::All,
    }
}

/// Said when the worker panicked: also that a Smart Redact covered nothing.
const CRASHED: &str =
    "Text recognition stopped unexpectedly: nothing was read or redacted. Please try again.";

/// Per-frame: collect results, dispatch queued jobs, show the card and the Grab
/// Text window.
pub fn show(ctx: &Context, ed: &mut Editor) {
    drop_closed(ed);
    while let Some(w) = &ed.ocr.worker {
        match w.rx.try_recv() {
            Ok(Msg::Step(step)) => {
                if let Some(r) = &mut ed.ocr.running {
                    r.step = Some(step);
                }
            }
            Ok(Msg::Done(job, res)) => {
                let cancelled = ed.ocr.running.take().is_some_and(|r| r.stopped());
                if !cancelled {
                    deliver(ed, job, res);
                    // The side panel, drawn before, still says that it runs.
                    ctx.request_repaint();
                }
            }
            Err(TryRecvError::Empty) => break,
            // After all it sent. It panicked, and the job it had is gone:
            // left as it was, Grab Text and Smart Redact were busy until a
            // restart. `dispatch` starts a new one for the next job; the
            // lost one is not tried again, as it may panic again.
            Err(TryRecvError::Disconnected) => {
                log::error!("OCR worker stopped");
                ed.ocr.worker = None;
                if ed.ocr.running.take().is_some_and(|r| !r.stopped()) {
                    ed.ocr.card.warn(CRASHED, None);
                }
            }
        }
    }
    if settle_held(ed) {
        ctx.request_repaint();
    }
    crate::redact_panel::end_if_changed(ed);
    // After the results: one that has its image read again queues that here,
    // and nothing asks for another frame to send it in
    // (`a_changed_image_is_sent_to_be_read_again_at_once`).
    dispatch(ctx, ed);
    let canvas = ed.ocr.canvas.take();
    let (tab, busy, progress) = (ed.tab().map(|t| t.id), ed.ocr.is_busy(), progress(ed));
    let OcrUi {
        card, keep_clear, ..
    } = &mut ed.ocr;
    let canvas = canvas.map(|rect| Canvas { rect, keep_clear });
    if card.show(ctx, canvas, tab, busy, progress.as_ref()) {
        cancel(ed);
        ctx.request_repaint();
    }
    result_window(ctx, ed);
}

/// Smart Redact of a capture that was closed is not worth finishing: the next
/// one can start (`closing_the_capture_ends_its_run`).
fn drop_closed(ed: &mut Editor) {
    let open = |tab: Option<u64>| tab.is_none_or(|id| ed.tabs.iter().any(|t| t.id == id));
    let ocr = &mut ed.ocr;
    let waiting = ocr.waiting.iter().map(|(job, _)| job.tab());
    if ocr.tabs().chain(waiting).all(open) {
        return;
    }
    if let Some(r) = ocr.running.as_ref().filter(|r| !open(r.tab)) {
        r.stop.store(true, Ordering::Relaxed);
    }
    ocr.held.take_if(|(job, _)| !open(job.tab()));
    ocr.waiting.retain(|(job, _)| open(job.tab()));
    ocr.pending.retain(|job| open(job.tab()));
    ocr.card.say(
        "Smart Redact: the capture was closed, nothing redacted",
        None,
    );
}

/// The job the card is about, and its Cancel ends.
enum Shown {
    Running,
    /// Its result waits for [`settle_held`].
    Held,
    Pending(usize),
}

/// The first job, unless it belongs to a capture that is not shown.
fn shown(ed: &Editor) -> Option<Shown> {
    let active = ed.tab().map(|t| t.id);
    let here = |tab: Option<u64>| tab.is_none() || tab == active;
    let ocr = &ed.ocr;
    if let Some(r) = &ocr.running
        && !r.stopped()
        && here(r.tab)
    {
        return Some(Shown::Running);
    }
    if let Some((job, _)) = &ocr.held
        && here(job.tab())
    {
        return Some(Shown::Held);
    }
    let next = ocr.pending.iter().position(|job| here(job.tab()));
    next.map(Shown::Pending)
}

/// What the card says of it.
fn progress(ed: &Editor) -> Option<Progress> {
    Some(match shown(ed)? {
        Shown::Running => step_progress(ed.ocr.running.as_ref().and_then(|r| r.step)),
        Shown::Held => Progress {
            text: WAITING.into(),
            part: None,
        },
        Shown::Pending(_) => step_progress(None),
    })
}

/// `None`: the worker has not said anything yet.
fn step_progress(step: Option<Step>) -> Progress {
    let of = |done: f32, all: f32| Some(done / all.max(1.0));
    let (text, part) = match step {
        None | Some(Step::Loading) => ("Preparing text recognition".into(), None),
        Some(Step::Downloading { done, total }) => (
            format!(
                "Downloading text recognition ({} of {} MB)",
                done / 1_000_000,
                total / 1_000_000
            ),
            of(done as f32, total as f32),
        ),
        Some(Step::Finding) => ("Looking for text".into(), None),
        Some(Step::Reading { line, lines }) => {
            let s = if lines == 1 { "" } else { "s" };
            (
                format!("Reading text: {line} of {lines} line{s}"),
                of(line as f32, lines as f32),
            )
        }
    };
    Progress { text, part }
}

/// The card's Cancel. The next run can start at once: the worker gets it when
/// it has stopped.
fn cancel(ed: &mut Editor) {
    let what = shown(ed);
    let ocr = &mut ed.ocr;
    match what {
        Some(Shown::Running) => {
            if let Some(r) = &ocr.running {
                r.stop.store(true, Ordering::Relaxed);
            }
        }
        Some(Shown::Held) => ocr.held = None,
        Some(Shown::Pending(i)) => {
            ocr.pending.remove(i);
        }
        None => {}
    }
    ocr.card.restart();
}

/// What the card says, or else what the Smart Redact panel shows, for scripts.
pub fn says(ed: &Editor) -> Option<String> {
    let said = || ed.ocr.card.said().map(str::to_owned);
    let redacted = || {
        let review = ed.ocr.review.as_ref()?;
        Some(items_redacted(review.redacted()))
    };
    progress(ed).map(|p| p.text).or_else(said).or_else(redacted)
}

fn items_redacted(n: usize) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} item{s} redacted")
}

/// Why a button that starts text recognition is disabled, as its label; `None`
/// while nothing runs.
pub fn busy_label(ed: &Editor) -> Option<&'static str> {
    let active = ed.tab().map(|t| t.id);
    let here = ed.ocr.tabs().any(|t| t.is_some() && t == active);
    if here {
        Some("Smart Redact is running")
    } else if ed.ocr.is_busy() {
        // Grab Text, or Smart Redact on another capture.
        Some("Text recognition is running")
    } else {
        None
    }
}

/// Send the next job to the worker if it is free, starting it if there is none.
fn dispatch(ctx: &Context, ed: &mut Editor) {
    while ed.ocr.running.is_none()
        && let Some(job) = ed.ocr.pending.pop_front()
    {
        let w = match ed.ocr.worker.take() {
            Some(w) => w,
            None => match spawn_worker(ctx, &ed.ocr) {
                Ok(w) => w,
                Err(e) => {
                    log::error!("OCR worker: {e}");
                    ed.ocr.pending.clear();
                    ed.ocr
                        .card
                        .warn("Text recognition could not be started", None);
                    return;
                }
            },
        };
        let w = ed.ocr.worker.insert(w);
        let running = Running {
            tab: job.tab(),
            panel: job.panel(),
            stop: job.stop.clone(),
            step: None,
        };
        if w.tx.send(job).is_err() {
            ed.ocr.worker = None;
            ed.ocr.card.warn(CRASHED, None);
            continue;
        }
        ed.ocr.running = Some(running);
    }
}

/// What the card says while a Smart Redact result waits.
const WAITING: &str = "Smart Redact waits for the edit in progress to end";

/// Said, as a warning, when a result has to wait for a capture not shown:
/// nobody may take that one for redacted.
const ELSEWHERE: &str = "Not redacted yet: Smart Redact finishes when you open that capture again.";

/// A finished job: a Smart Redact result waits for [`settle_held`]; Grab
/// Text (which does not change the document) shows at once, and so does a
/// failure.
fn deliver(ed: &mut Editor, job: Job, res: Result<Vec<TextLine>, String>) {
    match job.kind {
        JobKind::Redact(_) if res.is_err() => finish(ed, job, res),
        // Its image is not used any more: it goes while the result waits.
        JobKind::Redact(_) => {
            let job = Job {
                image: RgbaImage::new(0, 0),
                ..job
            };
            if ed.tab().map(|t| t.id) == job.tab() {
                ed.ocr.held = Some((job, res));
            } else {
                ed.ocr.card.warn(ELSEWHERE, None);
                ed.ocr.waiting.push((job, res));
            }
        }
        JobKind::GrabText => finish(ed, job, res),
    }
}

/// Applies the held Smart Redact result once no drag and no style slider is
/// in progress. Applied mid-drag (or while a style slider is held), its
/// undo step took the half-done edit as its "before", and the edit's own
/// step then went back past the redaction: one undo removed both, the next
/// brought back a half-drawn object (`a_redact_result_waits_for_an_edit_to_end`).
/// Settling the edit early instead would cut the user's drag short. `show`
/// runs after the canvas and the side panel, so the frame that ends the
/// edit applies the result. An open text box does not hold it: a box can
/// stay open for good, and the result goes beneath it (`Editor::add_objects`).
/// The result of a capture not shown waits until it is. Whether one was
/// applied.
fn settle_held(ed: &mut Editor) -> bool {
    let shown = ed.tab().map(|t| t.id);
    let ocr = &mut ed.ocr;
    if let Some(left) = ocr.held.take_if(|(job, _)| job.tab() != shown) {
        ocr.card.warn(ELSEWHERE, None);
        ocr.waiting.push(left);
    }
    if ocr.held.is_none()
        && let Some(i) = ocr.waiting.iter().position(|(job, _)| job.tab() == shown)
    {
        ocr.held = Some(ocr.waiting.remove(i));
    }
    if !matches!(ed.drag, crate::editor::Drag::None) || ed.style_edit_before.is_some() {
        return false;
    }
    let Some((job, res)) = ed.ocr.held.take() else {
        return false;
    };
    finish(ed, job, res);
    true
}

fn finish(ed: &mut Editor, job: Job, res: Result<Vec<TextLine>, String>) {
    let lines = match res {
        Ok(l) => l,
        Err(e) => {
            ed.ocr.card.warn(e, None);
            return;
        }
    };
    match job.kind {
        JobKind::GrabText => {
            let text = peekture_ocr::lines_to_text(&lines);
            // A second grab while the window is open adds to it.
            match &mut ed.ocr.result {
                Some(shown) if !shown.trim().is_empty() && !text.trim().is_empty() => {
                    shown.push_str("\n\n");
                    shown.push_str(&text);
                }
                Some(shown) if shown.trim().is_empty() => *shown = text,
                Some(_) => {}
                None => ed.ocr.result = Some(text),
            }
            ed.ocr.focus_result = true;
        }
        JobKind::Redact(redact) => {
            let Redact {
                tab,
                style,
                mut opts,
                seen,
                reading,
                panel,
            } = *redact;
            if panel {
                // They may be typed while the text is read.
                opts.keywords.clone_from(&ed.ocr.redact.keywords);
            }
            // Never on another capture ([`settle_held`] sees to it).
            let Some(doc) = ed.tab().filter(|t| t.id == tab).map(|t| &t.doc) else {
                return;
            };
            let bounds = doc.bounds();
            // Cropped, turned, resized, undone, … since: the boxes would land
            // beside the text, which stayed readable under "redacted 1 item"
            // (`a_changed_image_is_read_again_before_it_is_redacted`).
            let typing = ed.text_edit.as_ref().map(|te| te.id);
            // Read before it was typed in further: what it says now is not.
            let unread = typing.is_some_and(|id| {
                let read = seen.get(id);
                read.is_some() && read != doc.get(id)
            });
            if !still_shows(&seen, doc, typing) {
                // Maybe the last copy of the old image: gone before memory is
                // looked for.
                drop(seen);
                let said = if reading >= MAX_READINGS {
                    "Nothing redacted, the image kept changing. Click Smart Redact again."
                        .to_string()
                } else {
                    match read_to_redact(ed, style, opts, reading.saturating_add(1), panel) {
                        // The card starts again.
                        Ok(()) => return,
                        Err(e) => {
                            // The status bar has the reason too: said once.
                            ed.status = None;
                            format!("Nothing redacted, the image changed. {e}")
                        }
                    }
                };
                ed.ocr.card.warn(said, Some(tab));
                return;
            }
            let read = Read {
                lines,
                offset: job.offset,
            };
            let found = read.find(&opts, bounds);
            let n = found.len();
            let mut said = match n {
                0 => "Nothing found".to_string(),
                n => items_redacted(n),
            };
            // An empty panel is for own words. Not in the place of another
            // tool's properties.
            let empty = n == 0 && panel && ed.tool == Tool::Blur;
            let open =
                (n > 0 || empty) && crate::redact_panel::open(ed, tab, read, found, &opts, style);
            if open && n > 0 {
                // The panel says it.
                ed.ocr.card.restart();
                if unread {
                    let said = "The text being typed was not checked";
                    ed.ocr.card.say(said, Some(tab));
                }
                return;
            }
            if unread {
                said.push_str(" (the text being typed was not checked)");
            }
            ed.ocr.card.say(said, Some(tab));
        }
    }
}

/// The text read in an image.
pub(crate) struct Read {
    lines: Vec<TextLine>,
    /// Document position of the image's top-left pixel.
    offset: Pt,
}

#[cfg(test)]
impl Read {
    pub(crate) fn new(lines: Vec<TextLine>) -> Self {
        let offset = Pt::ZERO;
        Self { lines, offset }
    }
}

impl Read {
    /// What `opts` finds within `bounds`, as boxes in the document with a
    /// margin round the text.
    pub(crate) fn find(&self, opts: &RedactOptions, bounds: Rect) -> Vec<Redaction> {
        let mut found = peekture_ocr::find_matches(&self.lines, opts);
        for r in found.iter_mut().flat_map(|f| &mut f.rects) {
            *r = r.translate(self.offset).expand(2.0);
        }
        let seen = |r: &Rect| !r.intersect(&bounds).is_empty();
        found.retain(|f| f.rects.iter().any(seen));
        found
    }
}

/// `style`, the Blur tool's, but at [`MAX_BLUR`] or more, whatever the tool's
/// strength is: weaker ones leave text readable. Larger still for text so large that
/// this would not hide it, in a box `height` high
/// (`smart_redact_hides_text_whatever_the_strength`).
pub(crate) fn hiding(style: &Style, height: f32) -> Style {
    let mut s = style.clone();
    // A solid one too: its type may be changed later.
    s.intensity = s
        .intensity
        .max(MAX_BLUR)
        .max((height * peekture_ocr::HIDING_STRENGTH).ceil());
    // No colour at all is drawn black; a see-through one hides nothing.
    if s.fill.a > 0 {
        s.fill.a = 255;
    }
    s
}

/// The least strength of Smart Redact, and the highest the Blur tool's slider
/// goes to on an image up to Full HD; on a larger one it may go further.
pub const MAX_BLUR: f32 = 60.0;

fn result_window(ctx: &Context, ed: &mut Editor) {
    let tests = ed.ocr.held_back;
    let Some(text) = &mut ed.ocr.result else {
        return;
    };
    let mut close = false;
    let mut copied = None;
    let focus = std::mem::take(&mut ed.ocr.focus_result);
    let modal = egui::Modal::new(egui::Id::new("peekture-grab-text")).show(ctx, |ui| {
        ui.set_width(480.0);
        ui.heading("Grab Text");
        if text.trim().is_empty() {
            ui.label(
                RichText::new("No text was found in this area.")
                    .color(Palette::get(ui.ctx()).text_dim),
            );
        }
        ui.add_space(6.0);
        // A bordered white box, so it reads as text to select and copy.
        let pal = Palette::get(ui.ctx());
        let fill = if ui.visuals().dark_mode {
            ui.visuals().extreme_bg_color
        } else {
            egui::Color32::WHITE
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, pal.border))
            .corner_radius(4)
            .inner_margin(6)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        let r = ui.add(
                            egui::TextEdit::multiline(text)
                                .frame(egui::Frame::NONE)
                                .desired_rows(12)
                                .desired_width(f32::INFINITY),
                        );
                        if focus {
                            r.request_focus();
                        }
                    });
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked() {
                // Tests leave the user's clipboard alone.
                copied = Some(if tests {
                    Ok(())
                } else {
                    arboard::Clipboard::new().and_then(|mut c| c.set_text(text.clone()))
                });
                close = true;
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
    });
    if modal.should_close() {
        close = true;
    }
    match copied {
        Some(Ok(())) => ed.set_status("Text copied to clipboard"),
        Some(Err(e)) => ed.set_status(format!("Clipboard error: {e}")),
        None => {}
    }
    if close {
        ed.ocr.result = None;
    }
}

/// Tool Properties of the Grab Text tool.
pub fn grab_text_panel(ui: &mut Ui, ed: &mut Editor) {
    ui.label(
        "Drag over the image to recognize the text in that area, or click to read the whole image.",
    );
    ui.add_space(6.0);
    let busy = busy_label(ed);
    if ui
        .add_enabled(
            busy.is_none() && ed.active.is_some(),
            egui::Button::new(busy.unwrap_or("Grab text from whole image")),
        )
        .clicked()
    {
        grab_text(ed, None);
    }
    models_note(ui, ed);
}

/// Said where text recognition starts, until its models are there.
pub(crate) const FIRST_USE: &str =
    "The first use downloads the text recognition models (about 31 MB).";

fn models_note(ui: &mut Ui, ed: &Editor) {
    if !ed.ocr.models.present() {
        ui.add_space(4.0);
        ui.label(
            RichText::new(FIRST_USE)
                .small()
                .color(Palette::get(ui.ctx()).text_dim),
        );
    }
}

#[cfg(test)]
impl OcrUi {
    /// The style and options of the Smart Redact job waiting to go to the
    /// worker.
    pub fn queued_redact(&self) -> Option<(&Style, &RedactOptions)> {
        self.pending.iter().find_map(|j| match &j.kind {
            JobKind::Redact(r) => Some((&r.style, &r.opts)),
            JobKind::GrabText => None,
        })
    }
}

impl Editor {
    /// Shows `text` in the Grab Text result window, as after a recognition
    /// (used by the snapshot example and tests).
    pub fn show_grab_text_result(&mut self, text: impl Into<String>) {
        self.ocr.result = Some(text.into());
    }

    /// No text is read from here on, and nothing downloaded: a run goes on
    /// until it is cancelled or [`Self::redact_lines`] ends it (for
    /// `disable_native_ui`).
    pub(crate) fn hold_text_recognition(&mut self) {
        self.ocr.held_back = true;
        self.ocr.worker = None;
    }

    /// Shows the card as while Smart Redact on this capture is at `step`, with
    /// nothing running, and its `panel` if asked for (used by the snapshot
    /// example and tests).
    pub fn show_redact_at(&mut self, step: Step, panel: bool) {
        self.ocr.running = Some(Running {
            tab: self.tab().map(|t| t.id),
            panel,
            stop: Arc::default(),
            step: Some(step),
        });
        self.ocr.card.show_at_once();
    }

    /// Smart Redact of `lines`, as if they had been read in the capture shown
    /// after a click on the button, with the custom words `text` (none: those
    /// of this session).
    pub fn redact_lines(&mut self, lines: Vec<TextLine>, text: &str) {
        let Some((tab, seen)) = self.tab().map(|t| (t.id, t.doc.clone())) else {
            return;
        };
        if !text.is_empty() {
            text.clone_into(&mut self.ocr.redact.keywords);
        }
        let redact = Redact {
            tab,
            style: Tool::Blur.default_style(),
            opts: self.ocr.redact.clone(),
            seen,
            reading: 1,
            panel: true,
        };
        let job = Job {
            kind: JobKind::Redact(Box::new(redact)),
            image: RgbaImage::new(0, 0),
            offset: Pt::ZERO,
            stop: Arc::default(),
        };
        self.ocr.running = None;
        deliver(self, job, Ok(lines));
    }

    /// Shows the card with a result, as after Smart Redact.
    pub fn show_redact_result(&mut self, text: impl Into<String>) {
        self.ocr.running = None;
        self.ocr.card.say(text, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Drag;
    use peekture_doc::{BlurMode, Color};
    use peekture_ocr::Word;
    use serde_json::json;

    /// An editor with one 200 × 100 capture per entry, the first active, and
    /// no side panel: the card has the result.
    fn editor(captures: usize) -> Editor {
        let mut ed = Editor::default();
        ed.ocr.panel_hidden = true;
        for _ in 0..captures {
            ed.open(Document::new(RgbaImage::new(200, 100)), None);
        }
        ed.activate(0);
        ed
    }

    /// What the worker would answer for any image: one line holding an
    /// email address at (20, 30).
    fn email_line() -> Vec<TextLine> {
        let rect = Rect::from_xywh(20.0, 30.0, 80.0, 12.0);
        vec![TextLine {
            text: "jane@example.com".into(),
            rect,
            words: vec![Word {
                text: "jane@example.com".into(),
                rect,
            }],
        }]
    }

    /// Smart Redact on the active capture: the job it queued for the worker.
    fn start_redact(ed: &mut Editor) -> Job {
        let opts = ed.ocr.redact.clone();
        smart_redact(ed, &Style::default(), opts).unwrap();
        let job = ed.ocr.pending.pop_front().expect("a job was queued");
        assert!(ed.ocr.pending.is_empty());
        job
    }

    fn blurs(doc: &Document) -> usize {
        doc.objects
            .iter()
            .filter(|o| matches!(o.kind, ObjectKind::Blur { .. }))
            .count()
    }

    fn status(ed: &Editor) -> &str {
        ed.status.as_ref().map_or("", |(s, _)| s.as_str())
    }

    /// The result the card shows.
    fn said(ed: &Editor) -> &str {
        ed.ocr.card.said().unwrap_or_default()
    }

    /// The progress the card shows.
    fn progress_text(ed: &Editor) -> Option<String> {
        progress(ed).map(|p| p.text)
    }

    /// The Blur tool may draw ellipses; Smart Redact covers its boxes to the
    /// corners all the same, or the ends of the text stay readable.
    #[test]
    fn smart_redact_covers_whole_boxes() {
        let mut ed = editor(1);
        let style = Style {
            shape: ShapeKind::Ellipse,
            intensity: 17.0,
            ..Style::default()
        };
        let opts = ed.ocr.redact.clone();
        smart_redact(&mut ed, &style, opts).unwrap();
        let (queued, _) = ed.ocr.queued_redact().unwrap();
        assert_eq!(queued.shape, ShapeKind::Rectangle);
        assert_eq!(queued.intensity, 17.0);
    }

    /// Smart Redact covers at the highest strength, or half the height of a
    /// box if that is more, and never see-through.
    #[test]
    fn smart_redact_hides_text_whatever_the_strength() {
        // The second box is 164 px high with the margin round it, of which the
        // image shows 10.
        let mut lines = email_line();
        let mut cut = email_line().remove(0);
        cut.rect = Rect::from_xywh(20.0, 92.0, 80.0, 160.0);
        cut.words[0].rect = cut.rect;
        lines.push(cut);
        for blur in [BlurMode::Gaussian, BlurMode::Pixelate, BlurMode::Solid] {
            for (chosen, used) in [
                (2.0, [60.0, 82.0]),
                (30.0, [60.0, 82.0]),
                (90.0, [90.0, 90.0]),
            ] {
                let mut ed = editor(1);
                let style = Style {
                    blur,
                    intensity: chosen,
                    fill: Color::rgba(10, 20, 30, 90),
                    ..Style::default()
                };
                let opts = ed.ocr.redact.clone();
                smart_redact(&mut ed, &style, opts).unwrap();
                let job = ed.ocr.pending.pop_front().unwrap();
                finish(&mut ed, job, Ok(lines.clone()));
                let objects = &ed.doc().unwrap().objects;
                let strengths: Vec<f32> = objects.iter().map(|o| o.style.intensity).collect();
                assert_eq!(strengths, used, "{blur:?} {chosen}");
                // Black boxes, whatever the tool does; a colour chosen later
                // is not see-through either.
                let look = |s: &Style| (s.blur, s.fill);
                let black = (BlurMode::Solid, Color::BLACK);
                assert!(objects.iter().all(|o| look(&o.style) == black));
                assert_eq!(hiding(&style, 9.0).fill, Color::rgb(10, 20, 30));
            }
        }
    }

    #[test]
    fn grab_text_outside_the_image_says_so() {
        let mut ed = editor(1);
        // Wholly left of the 200 × 100 image, on the canvas around it.
        grab_text(&mut ed, Some(Rect::from_xywh(-80.0, 10.0, 50.0, 30.0)));
        assert!(ed.ocr.pending.is_empty());
        assert_eq!(status(&ed), "Grab Text: the area is outside the image");

        // Partly inside: the part inside is read, no message.
        let mut ed = editor(1);
        grab_text(&mut ed, Some(Rect::from_xywh(-20.0, 10.0, 50.0, 30.0)));
        let job = ed.ocr.pending.pop_front().expect("a job was queued");
        assert_eq!((job.image.width(), job.image.height()), (30, 30));
        assert_eq!(status(&ed), "");
    }

    #[test]
    fn a_redact_result_lands_on_its_own_capture() {
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        finish(&mut ed, job, Ok(email_line()));
        let t = ed.tab().unwrap();
        assert_eq!(blurs(&t.doc), 1);
        assert_eq!(t.history.undo_label(), Some("Smart Redact"));
        assert_eq!(said(&ed), "1 item redacted");
    }

    /// What the app does with the worker's answer to `job` once a frame is
    /// drawn: the test is the worker.
    fn answer_in_a_frame(ed: &mut Editor, job: Job) {
        answer_with(ed, job, Ok(email_line()));
    }

    fn answer_with(ed: &mut Editor, job: Job, res: Result<Vec<TextLine>, String>) {
        let (tx, _jobs) = channel();
        let (answers, rx) = channel();
        ed.ocr.worker = Some(Worker { tx, rx });
        ed.ocr.running = Some(Running {
            tab: job.tab(),
            panel: job.panel(),
            stop: job.stop.clone(),
            step: None,
        });
        answers.send(Msg::Done(job, res)).unwrap();
        show(&Context::default(), ed);
    }

    const CLOSED: &str = "Smart Redact: the capture was closed, nothing redacted";

    /// Closing a capture while its text is read moves the tabs after it: the
    /// result was applied to whichever capture took its place.
    #[test]
    fn a_redact_result_for_a_closed_capture_is_dropped() {
        // [A, B], A redacted, A closed: B takes its place.
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        ed.close(0);
        assert_eq!(ed.active, Some(0));
        answer_in_a_frame(&mut ed, job);
        let t = ed.tab().unwrap();
        assert_eq!(blurs(&t.doc), 0);
        assert!(!t.history.can_undo());
        assert_eq!(said(&ed), CLOSED);

        // [A, B, C], B redacted, B closed: C takes its place.
        let mut ed = editor(3);
        ed.activate(1);
        let job = start_redact(&mut ed);
        ed.close(1);
        assert_eq!(ed.active, Some(1));
        answer_in_a_frame(&mut ed, job);
        assert!(ed.tabs.iter().all(|t| blurs(&t.doc) == 0));

        // Closed while its result waits.
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        ed.activate(1);
        answer_in_a_frame(&mut ed, job);
        ed.close(0);
        show(&Context::default(), &mut ed);
        assert!(ed.ocr.waiting.is_empty());
        assert_eq!((said(&ed), total_blurs(&ed)), (CLOSED, 0));

        // The only capture closed.
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        ed.close(0);
        answer_in_a_frame(&mut ed, job);
        assert_eq!(said(&ed), CLOSED);

        // Switched away and back: the result is for the capture shown.
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        ed.activate(1);
        ed.activate(0);
        finish(&mut ed, job, Ok(email_line()));
        assert_eq!(blurs(&ed.tab().unwrap().doc), 1);
    }

    /// Another capture is shown when the text has been read: the result was
    /// thrown away. It waits, while others can be redacted, and is applied
    /// where it belongs once that is shown, unless it changed.
    #[test]
    fn a_redact_result_waits_for_its_capture() {
        for change in [false, true] {
            let mut ed = editor(3);
            ed.ocr.panel_hidden = false;
            let ctx = Context::default();
            let first = start_redact(&mut ed);
            ed.activate(1);
            answer_in_a_frame(&mut ed, first);
            assert_eq!((said(&ed), total_blurs(&ed)), (ELSEWHERE, 0));
            assert!(!ed.ocr.is_busy() && busy_label(&ed).is_none());
            let second = start_redact(&mut ed);
            ed.activate(2);
            answer_in_a_frame(&mut ed, second);
            assert_eq!((ed.ocr.waiting.len(), total_blurs(&ed)), (2, 0));

            ed.activate(0);
            if change {
                ed.run("image.rotate", &json!({})).unwrap();
            }
            show(&ctx, &mut ed);
            assert_eq!(total_blurs(&ed), usize::from(!change));
            assert_eq!(blurs(ed.doc().unwrap()), usize::from(!change));
            assert_eq!(crate::redact_panel::is_shown(&mut ed), !change);
            assert_eq!(ed.ocr.is_busy(), change, "read again");
            assert_eq!(ed.ocr.waiting.len(), 1);
            // Run again at once, instead of the result that waits.
            if !change {
                ed.activate(1);
                start_redact(&mut ed);
                assert!(ed.ocr.waiting.is_empty());
            }
        }

        // Left during the drag it waited for, which ends then.
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        start_drawing(&mut ed);
        deliver(&mut ed, job, Ok(email_line()));
        settle_held(&mut ed);
        ed.activate(1);
        settle_held(&mut ed);
        assert!(!ed.ocr.is_busy());
        assert_eq!(said(&ed), ELSEWHERE);
        assert_eq!(total_blurs(&ed), 1, "the one drawn");
        ed.activate(0);
        settle_held(&mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 2);

        // Nothing to wait for: a failure is said at once.
        let job = start_redact(&mut ed);
        ed.activate(1);
        deliver(&mut ed, job, Err("no text".into()));
        assert_eq!(said(&ed), "no text");
        assert!(ed.ocr.waiting.is_empty());
    }

    /// With something found the panel says it, not the card too.
    #[test]
    fn the_card_or_the_panel_says_what_was_found() {
        for (lines, hidden, card, all) in [
            (Vec::new(), false, "Nothing found", "Nothing found"),
            (email_line(), false, "", "1 item redacted"),
            (email_line(), true, "1 item redacted", "1 item redacted"),
        ] {
            let mut ed = editor(1);
            ed.ocr.panel_hidden = hidden;
            let job = start_redact(&mut ed);
            let panel = !hidden && !lines.is_empty();
            finish(&mut ed, job, Ok(lines));
            assert_eq!(said(&ed), card);
            assert_eq!(says(&ed).as_deref(), Some(all), "for scripts");
            assert_eq!(crate::redact_panel::is_shown(&mut ed), panel);
            assert_eq!(ed.ocr.show_review, panel);
        }
    }

    /// Started by the button, the panel is there from the click on, and stays
    /// for own words when nothing is found. It takes no other tool's place, and
    /// is gone when the run fails or is cancelled. A script's run has no panel
    /// to begin with.
    #[test]
    fn the_panel_opens_with_the_run() {
        let words = |ed: &mut Editor, words: &str| words.clone_into(&mut ed.ocr.redact.keywords);
        let run = |button: bool, tool: Tool| {
            let mut ed = editor(2);
            ed.ocr.panel_hidden = false;
            ed.tool = tool;
            let style = Tool::Blur.default_style();
            if button {
                smart_redact_in_panel(&mut ed, &style).unwrap();
            } else {
                let opts = ed.ocr.redact.clone();
                smart_redact(&mut ed, &style, opts).unwrap();
            }
            ed
        };
        let no_text = Vec::<TextLine>::new;
        let shown = crate::redact_panel::is_shown;
        for (button, tool, reading) in [
            (true, Tool::Blur, true),
            (true, Tool::Arrow, false),
            (false, Tool::Blur, false),
        ] {
            let mut ed = run(button, tool);
            assert_eq!(is_reading(&ed), reading);
            let job = ed.ocr.pending.pop_front().unwrap();
            assert!(!is_reading(&ed));
            deliver(&mut ed, job, Ok(no_text()));
            assert_eq!(is_reading(&ed), reading, "until it is applied");
            settle_held(&mut ed);
            assert_eq!((said(&ed), is_reading(&ed)), ("Nothing found", false));
            assert_eq!(shown(&mut ed), reading);
            assert!(!ed.ocr.show_review, "nothing to see");
            let t = ed.tab().unwrap();
            assert!(!t.history.can_undo());
        }

        // Not on another capture; a failure and Cancel end it.
        let mut ed = run(true, Tool::Blur);
        ed.activate(1);
        assert!(!is_reading(&ed));
        ed.activate(0);
        cancel(&mut ed);
        assert!(!is_reading(&ed) && !shown(&mut ed));
        let mut ed = run(true, Tool::Blur);
        let job = ed.ocr.pending.pop_front().unwrap();
        answer_with(&mut ed, job, Err("no".into()));
        assert!(!is_reading(&ed) && !shown(&mut ed));

        // Words typed meanwhile count; the image read again keeps the panel.
        let mut ed = run(true, Tool::Blur);
        let job = ed.ocr.pending.pop_front().unwrap();
        words(&mut ed, "jane");
        ed.run("image.rotate", &json!({})).unwrap();
        finish(&mut ed, job, Ok(email_line()));
        assert!(is_reading(&ed));
        let job = ed.ocr.pending.pop_front().unwrap();
        finish(&mut ed, job, Ok(email_line()));
        assert!(shown(&mut ed));
        assert_eq!(says(&ed).unwrap(), "2 items redacted", "address and word");
        assert_eq!(ed.ocr.redact.keywords, "jane");
    }

    /// An editor in a window of its own, a tenth of a second per frame, and the
    /// worker's ends of its channels.
    struct Bench {
        harness: egui_kittest::Harness<'static, Editor>,
        jobs: Receiver<Job>,
        answers: Sender<Msg>,
    }

    impl Bench {
        fn new(captures: usize) -> Self {
            let mut ed = editor(captures);
            let (tx, jobs) = channel();
            let (answers, rx) = channel();
            ed.ocr.worker = Some(Worker { tx, rx });
            let harness = egui_kittest::Harness::builder()
                .with_step_dt(0.1)
                .build_ui_state(
                    |ui, ed: &mut Editor| {
                        ed.ocr.canvas = Some(ui.max_rect());
                        show(ui.ctx(), ed);
                    },
                    ed,
                );
            Self {
                harness,
                jobs,
                answers,
            }
        }

        fn ed(&mut self) -> &mut Editor {
            self.harness.state_mut()
        }

        /// Smart Redact on the capture shown.
        fn redact(&mut self) {
            let opts = self.ed().ocr.redact.clone();
            smart_redact(self.ed(), &Style::default(), opts).unwrap();
        }

        fn tenths(&mut self, n: usize) {
            self.harness.run_steps(n);
        }

        fn sees(&self, text: &str) -> bool {
            use egui_kittest::kittest::Queryable;
            self.harness.query_by_label(text).is_some()
        }

        fn cancel(&mut self) {
            use egui_kittest::kittest::Queryable;
            self.harness.get_by_label("Cancel").click();
            self.tenths(2);
        }
    }

    const PREPARING: &str = "Preparing text recognition";

    /// A short run shows no progress, only its result; a longer one what it is
    /// doing. The result goes by itself.
    #[test]
    fn the_card_waits_a_moment_and_leaves_by_itself() {
        let mut b = Bench::new(1);
        b.redact();
        b.tenths(2);
        assert!(!b.sees(PREPARING) && !b.sees("Cancel"), "too early");
        let job = b.jobs.try_recv().unwrap();
        b.answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        b.tenths(2);
        assert!(b.sees("1 item redacted") && !b.sees("Cancel"));
        assert_eq!(status(b.ed()), "", "not said twice");
        b.tenths(40);
        assert!(b.sees("1 item redacted"));
        b.tenths(15);
        assert!(!b.sees("1 item redacted"));

        b.redact();
        b.tenths(6);
        assert!(b.sees(PREPARING) && b.sees("Cancel"));
        for (step, text) in [
            (
                Step::Downloading {
                    done: 12_400_000,
                    total: 31_190_469,
                },
                "Downloading text recognition (12 of 31 MB)",
            ),
            (Step::Loading, PREPARING),
            (Step::Finding, "Looking for text"),
            (
                Step::Reading {
                    line: 12,
                    lines: 40,
                },
                "Reading text: 12 of 40 lines",
            ),
            (
                Step::Reading { line: 1, lines: 1 },
                "Reading text: 1 of 1 line",
            ),
        ] {
            b.answers.send(Msg::Step(step)).unwrap();
            b.tenths(1);
            assert!(b.sees(text), "{text}");
        }
        let job = b.jobs.try_recv().unwrap();
        b.answers.send(Msg::Done(job, Ok(Vec::new()))).unwrap();
        b.tenths(2);
        assert!(b.sees("Nothing found") && !b.sees("Cancel"));
        // Asked again before it has gone: it goes at once.
        b.redact();
        b.tenths(1);
        assert!(!b.sees("Nothing found"));
    }

    /// Cancel at any step: the card goes, nothing is redacted whatever the
    /// worker still brings, and Smart Redact can start again at once.
    #[test]
    fn cancel_ends_the_run_and_the_next_can_start_at_once() {
        let mut b = Bench::new(1);
        let steps = [
            None,
            Some(Step::Downloading { done: 0, total: 9 }),
            Some(Step::Loading),
            Some(Step::Finding),
            Some(Step::Reading { line: 1, lines: 3 }),
        ];
        b.redact();
        b.tenths(6);
        let mut job = b.jobs.try_recv().unwrap();
        for step in steps {
            if let Some(step) = step {
                b.answers.send(Msg::Step(step)).unwrap();
                b.tenths(1);
            }
            b.cancel();
            assert!(job.stop.load(Ordering::Relaxed), "{step:?}: told");
            assert!(!b.ed().ocr.is_busy(), "{step:?}");
            assert_eq!(busy_label(b.ed()), None);
            assert!(!b.sees("Cancel"), "{step:?}");
            // Again, with the worker still at the old one.
            b.redact();
            b.tenths(6);
            assert!(b.sees(PREPARING), "{step:?}: waits for the worker");
            assert!(b.jobs.try_recv().is_err(), "{step:?}");
            // The old one was through already.
            b.answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
            b.tenths(2);
            assert_eq!(total_blurs(b.ed()), 0, "{step:?}");
            job = b.jobs.try_recv().unwrap();
            assert!(!job.stop.load(Ordering::Relaxed), "{step:?}");
        }
        // One that has not gone to the worker yet.
        b.cancel();
        b.redact();
        b.tenths(6);
        b.cancel();
        assert!(!b.ed().ocr.is_busy());
        // The last one, not cancelled, redacts.
        b.redact();
        b.answers
            .send(Msg::Done(job, Err("cancelled".into())))
            .unwrap();
        b.tenths(1);
        assert_eq!(b.ed().ocr.card.said(), None, "a cancelled run says nothing");
        let job = b.jobs.try_recv().unwrap();
        b.answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        b.tenths(2);
        assert_eq!(total_blurs(b.ed()), 1);
    }

    /// The worker breaks down while it stops: nothing to report.
    #[test]
    fn a_crash_after_cancel_is_not_reported() {
        let mut b = Bench::new(1);
        b.redact();
        b.tenths(6);
        b.cancel();
        let (answers, _) = channel();
        drop(std::mem::replace(&mut b.answers, answers));
        b.tenths(2);
        assert_eq!(said(b.ed()), "");
        assert!(b.ed().ocr.running.is_none() && b.ed().ocr.worker.is_none());
    }

    /// Smart Redact's card is on its own capture only. Grab Text's is on any,
    /// as its window opens on any.
    #[test]
    fn the_card_belongs_to_its_capture() {
        let mut b = Bench::new(2);
        b.redact();
        b.tenths(6);
        assert!(b.sees("Cancel"));
        assert_eq!(busy_label(b.ed()), Some("Smart Redact is running"));
        b.ed().activate(1);
        b.tenths(2);
        assert!(!b.sees("Cancel"));
        assert_eq!(busy_label(b.ed()), Some("Text recognition is running"));
        b.ed().activate(0);
        b.tenths(2);
        assert!(b.sees("Cancel"));
        let job = b.jobs.try_recv().unwrap();
        b.answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        b.tenths(2);
        assert!(b.sees("1 item redacted"));
        b.ed().activate(1);
        b.tenths(2);
        assert!(!b.sees("1 item redacted"));

        grab_text(b.ed(), None);
        b.tenths(6);
        assert_eq!(busy_label(b.ed()), Some("Text recognition is running"));
        b.ed().activate(0);
        b.tenths(2);
        assert!(b.sees("Cancel"));
    }

    /// Without internet the card says so in plain words, and long enough to be
    /// read.
    #[test]
    fn a_failed_run_says_why_for_longer() {
        let e = OcrError::Download {
            file: "m.tar".into(),
            msg: "io: No such host is known".into(),
        };
        let plain = "Could not download the text recognition. Check the internet connection.";
        assert_eq!(failure(&e), plain);
        let full = OcrError::Io(std::io::Error::other("the disk is full"));
        assert!(failure(&full).contains("the disk is full"));

        let mut b = Bench::new(1);
        b.redact();
        b.tenths(1);
        let job = b.jobs.try_recv().unwrap();
        b.answers.send(Msg::Done(job, Err(failure(&e)))).unwrap();
        b.tenths(2);
        assert!(b.sees(plain));
        b.tenths(120);
        assert!(b.sees(plain));
        b.tenths(40);
        assert!(!b.sees(plain));
    }

    /// Closed, a capture needs no redaction: the worker is told to stop, and
    /// the capture that takes its place can be redacted at once.
    #[test]
    fn closing_the_capture_ends_its_run() {
        let mut b = Bench::new(2);
        b.redact();
        b.tenths(6);
        let job = b.jobs.try_recv().unwrap();
        b.ed().close(0);
        b.tenths(2);
        assert!(job.stop.load(Ordering::Relaxed));
        assert!(b.sees(CLOSED) && !b.sees("Cancel"));
        b.redact();
        b.answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        b.tenths(1);
        assert_eq!(total_blurs(b.ed()), 0);
        let job = b.jobs.try_recv().unwrap();
        b.answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        b.tenths(1);
        assert_eq!(total_blurs(b.ed()), 1);
    }

    /// What `show` does with the worker's answer to `job`.
    fn answer(ed: &mut Editor, job: Job) {
        deliver(ed, job, Ok(email_line()));
        settle_held(ed);
    }

    fn undo_label(ed: &Editor) -> Option<&str> {
        ed.tab().and_then(|t| t.history.undo_label())
    }

    /// A result that arrives while the user drags or holds a
    /// style slider waits for that edit to end. Applied at once, its undo
    /// step took the half-done edit as its "before" and the edit's own step
    /// went back past it: one undo removed the redaction and the user's
    /// edit together, the next brought back a half-drawn object.
    #[test]
    fn a_redact_result_waits_for_an_edit_to_end() {
        // Drawing a blur by hand while the text is read (as the canvas
        // does: the object is in the document, the step comes on release).
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        let d0 = ed.doc().unwrap().clone();
        let mine = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Blur {
                rect: Rect::from_xywh(120.0, 60.0, 30.0, 20.0),
            },
            Style::default(),
        );
        ed.drag = Drag::Create {
            before: d0.clone(),
            id: mine,
            start: Pt::new(120.0, 60.0),
        };
        answer(&mut ed, job);
        assert_eq!(blurs(ed.doc().unwrap()), 1, "nothing added mid-drag");
        assert!(ed.ocr.is_busy());
        assert_eq!(progress_text(&ed).as_deref(), Some(WAITING));
        settle_held(&mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 1, "still waiting");
        // Released.
        ed.drag = Drag::None;
        ed.commit("Add Blur", d0);
        settle_held(&mut ed);
        assert!(!ed.ocr.is_busy());
        assert_eq!(progress_text(&ed), None);
        assert_eq!(blurs(ed.doc().unwrap()), 2);
        assert_eq!(undo_label(&ed), Some("Smart Redact"));
        ed.undo();
        let doc = ed.doc().unwrap();
        assert_eq!(blurs(doc), 1, "one undo takes back the redaction only");
        assert!(doc.get(mine).is_some());
        ed.undo();
        assert_eq!(blurs(ed.doc().unwrap()), 0);
        assert!(!ed.tab().unwrap().history.can_undo());

        // Holding a style slider (Tool Properties): the style changes live,
        // the step comes when the mouse is let go.
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        ed.style_edit_before = ed.doc().cloned();
        ed.tab_mut().unwrap().doc.corner_radius = 8.0;
        answer(&mut ed, job);
        assert_eq!(blurs(ed.doc().unwrap()), 0, "nothing added mid-slide");
        let before = ed.style_edit_before.take().unwrap();
        ed.commit("Change Style", before);
        settle_held(&mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 1);
        ed.undo();
        let doc = ed.doc().unwrap();
        assert_eq!((blurs(doc), doc.corner_radius), (0, 8.0));
        ed.undo();
        assert_eq!(ed.doc().unwrap().corner_radius, 0.0);
    }

    /// A text box may stay open for good: a result that arrives meanwhile is
    /// applied at once, beneath the text edit, which stays open. It waited
    /// for the box to close, repainting every frame.
    #[test]
    fn a_redact_result_goes_beneath_an_open_text_box() {
        let mut ed = editor(1);
        let text = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(120.0, 60.0, 60.0, 20.0),
                text: "hi".into(),
            },
            Style::default(),
        );
        let job = start_redact(&mut ed);
        ed.begin_text_edit(text);
        if let Some(te) = &mut ed.text_edit {
            te.buffer = "hel".into();
        }
        answer(&mut ed, job);
        assert_eq!(blurs(ed.doc().unwrap()), 1, "applied while typing");
        assert!(!ed.ocr.is_busy(), "nothing left waiting");
        assert_eq!(progress_text(&ed), None);
        let te = ed.text_edit.as_ref().expect("the text box stays open");
        assert_eq!((te.id, te.buffer.as_str()), (text, "hel"));
        assert_eq!(undo_label(&ed), Some("Smart Redact"));

        if let Some(te) = &mut ed.text_edit {
            te.buffer = "hello".into();
        }
        ed.commit_text_edit();
        assert_eq!(undo_label(&ed), Some("Edit Text"));
        let doc = ed.doc().unwrap();
        assert_eq!(blurs(doc), 1);
        assert_eq!(doc.get(text).and_then(|o| o.text()), Some("hello"));
        // Undo takes back the text, then the redaction.
        ed.undo();
        let doc = ed.doc().unwrap();
        assert_eq!(blurs(doc), 1);
        assert_eq!(doc.get(text).and_then(|o| o.text()), Some("hi"));
        ed.undo();
        let doc = ed.doc().unwrap();
        assert_eq!(blurs(doc), 0);
        assert_eq!(doc.get(text).and_then(|o| o.text()), Some("hi"));
        assert!(!ed.tab().unwrap().history.can_undo());
        ed.redo();
        ed.redo();
        let doc = ed.doc().unwrap();
        assert_eq!(blurs(doc), 1);
        assert_eq!(doc.get(text).and_then(|o| o.text()), Some("hello"));
        let ids: std::collections::HashSet<u64> = doc.objects.iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), doc.objects.len(), "ids unique");

        // The box closed with its text as it was: the redaction is the only
        // step, and undo takes it back.
        let mut ed = editor(1);
        let text = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(120.0, 60.0, 60.0, 20.0),
                text: "hi".into(),
            },
            Style::default(),
        );
        let job = start_redact(&mut ed);
        ed.begin_text_edit(text);
        answer(&mut ed, job);
        ed.commit_text_edit();
        assert_eq!(undo_label(&ed), Some("Smart Redact"));
        assert_eq!(blurs(ed.doc().unwrap()), 1);
        ed.undo();
        assert_eq!(blurs(ed.doc().unwrap()), 0);
        assert!(!ed.tab().unwrap().history.can_undo());
    }

    /// Starts drawing a blur by hand, as the canvas does: the object is in
    /// the document, the drag holds the document from before.
    fn start_drawing(ed: &mut Editor) -> Document {
        let d0 = ed.doc().unwrap().clone();
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Blur {
                rect: Rect::from_xywh(120.0, 60.0, 30.0, 20.0),
            },
            Style::default(),
        );
        ed.drag = Drag::Create {
            before: d0.clone(),
            id,
            start: Pt::new(120.0, 60.0),
        };
        d0
    }

    /// The frame loop applies a held result once the edit ends: nothing else
    /// would, and Smart Redact would stay busy for good.
    #[test]
    fn show_applies_a_held_result_once_the_edit_ends() {
        let ctx = Context::default();
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        let d0 = start_drawing(&mut ed);
        deliver(&mut ed, job, Ok(email_line()));
        show(&ctx, &mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 1, "waits while drawing");
        ed.drag = Drag::None;
        ed.commit("Add Blur", d0);
        show(&ctx, &mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 2);
        assert!(!ed.ocr.is_busy());
    }

    /// While a result waits, a Grab Text sent by the Capture program may
    /// run: the card shows its progress, and goes on showing it (not the
    /// wait) once the result is applied.
    #[test]
    fn the_card_says_what_runs() {
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        let d0 = start_drawing(&mut ed);
        deliver(&mut ed, job, Ok(email_line()));
        // A Grab Text job sent to the worker meanwhile.
        ed.ocr.running = Some(Running {
            tab: None,
            panel: false,
            stop: Arc::default(),
            step: Some(Step::Finding),
        });
        settle_held(&mut ed);
        assert_eq!(progress_text(&ed).as_deref(), Some("Looking for text"));
        ed.drag = Drag::None;
        ed.commit("Add Blur", d0);
        settle_held(&mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 2);
        assert_eq!(progress_text(&ed).as_deref(), Some("Looking for text"));
    }

    /// Grab Text does not change the document: its result shows at once,
    /// even mid-drag.
    #[test]
    fn grab_text_shows_at_once_during_a_drag() {
        let mut ed = editor(1);
        start_drawing(&mut ed);
        let job = Job {
            kind: JobKind::GrabText,
            image: RgbaImage::new(1, 1),
            offset: Pt::new(0.0, 0.0),
            stop: Arc::default(),
        };
        deliver(&mut ed, job, Ok(email_line()));
        assert_eq!(ed.ocr.result.as_deref(), Some("jane@example.com"));
        assert!(!ed.ocr.is_busy());
    }

    /// An editor with one white 200 × 100 capture, a black block where
    /// [`email_line`] has its text: no turn or flip looks the same.
    fn marked_editor() -> Editor {
        let image = RgbaImage::from_fn(200, 100, |x, y| {
            let ink = (20..100).contains(&x) && (30..42).contains(&y);
            let v = if ink { 0 } else { 255 };
            image::Rgba([v, v, v, 255])
        });
        let mut ed = Editor::default();
        ed.ocr.panel_hidden = true;
        ed.open(Document::new(image), None);
        ed
    }

    /// A shadow near the edge would grow the canvas, a change of the image.
    fn no_shadow() -> Style {
        Style {
            shadow: false,
            ..Style::default()
        }
    }

    fn total_blurs(ed: &Editor) -> usize {
        ed.tabs.iter().map(|t| blurs(&t.doc)).sum()
    }

    /// The image changed while its text was read: the boxes of the old image
    /// are not put on the new one, which is read in its turn.
    #[test]
    fn a_changed_image_is_read_again_before_it_is_redacted() {
        let crop = json!({ "x": 10, "y": 20, "width": 150, "height": 70 });
        for (change, params) in [
            ("image.crop", crop.clone()),
            ("image.rotate", json!({})),
            ("image.resize", json!({ "width": 400 })),
            // The same size, the text elsewhere.
            ("image.flipHorizontal", json!({})),
        ] {
            let mut ed = marked_editor();
            let job = start_redact(&mut ed);
            // Options changed since the click are not for this redaction.
            ed.ocr.redact.emails = false;
            ed.run(change, &params).unwrap();
            // Also when nothing was found in the old image.
            deliver(&mut ed, job, Ok(Vec::new()));
            settle_held(&mut ed);
            assert_eq!(total_blurs(&ed), 0, "{change}");
            assert_eq!(said(&ed), "", "{change}: the card starts again");
            assert!(progress_text(&ed).is_some(), "{change}");
            assert!(ed.ocr.queued_redact().unwrap().1.emails);
            let again = ed.ocr.pending.pop_front().unwrap();
            assert!(again.image == *ed.doc().unwrap().base, "{change}");
            answer(&mut ed, again);
            assert_eq!(total_blurs(&ed), 1, "{change}");
            assert!(!ed.ocr.is_busy());
        }

        // Undone before the result came.
        let mut ed = marked_editor();
        ed.run("image.crop", &crop).unwrap();
        let job = start_redact(&mut ed);
        ed.undo();
        answer(&mut ed, job);
        assert_eq!(total_blurs(&ed), 0);
        assert!(ed.ocr.is_busy(), "read again");
    }

    /// The text of an object is read too: moved or gone, its box would lie
    /// beside it or uncover what was beneath.
    #[test]
    fn a_moved_or_removed_object_is_read_again() {
        for remove in [false, true] {
            let mut ed = marked_editor();
            let rect = Rect::from_xywh(20.0, 60.0, 100.0, 30.0);
            let text = "jane@example.com".into();
            let kind = ObjectKind::Text { rect, text };
            let id = ed.tab_mut().unwrap().doc.add(kind, no_shadow());
            let job = start_redact(&mut ed);
            ed.edit("Move", |d| {
                if remove {
                    d.remove(id);
                } else if let Some(o) = d.get_mut(id) {
                    o.translate(Pt::new(30.0, 0.0));
                }
            });
            answer(&mut ed, job);
            assert_eq!(total_blurs(&ed), 0, "removed: {remove}");
            assert_eq!(ed.ocr.pending.len(), 1, "removed: {remove}");
        }
    }

    /// Going on annotating while the text is read costs no new reading, nor
    /// does a change taken back; a magnifier does, as it shows text again.
    #[test]
    fn an_annotation_does_not_read_the_image_again() {
        let rect = Rect::from_xywh(120.0, 60.0, 40.0, 20.0);
        let mut ed = marked_editor();
        let style = no_shadow();
        let doc = &mut ed.tab_mut().unwrap().doc;
        doc.add(ObjectKind::Shape { rect }, style.clone());
        let job = start_redact(&mut ed);
        ed.edit("Add Shape", |d| {
            // One above what was there, one beneath.
            d.add(ObjectKind::Shape { rect }, style.clone());
            let id = d.add(ObjectKind::Shape { rect }, style.clone());
            d.send_to_back(id);
        });
        // The same pixels in a new copy.
        let before = ed.doc().unwrap().base.clone();
        ed.tab_mut().unwrap().doc.base = Arc::new((*before).clone());
        answer(&mut ed, job);
        assert_eq!(said(&ed), "1 item redacted");
        assert!(!ed.ocr.is_busy());

        let pixels = Arc::new(RgbaImage::new(4, 4));
        for kind in [
            ObjectKind::Magnify { rect, source: None },
            ObjectKind::Image { rect, pixels },
        ] {
            let mut ed = marked_editor();
            let job = start_redact(&mut ed);
            ed.edit("Add", |d| {
                d.add(kind, style.clone());
            });
            answer(&mut ed, job);
            assert_eq!(total_blurs(&ed), 0);
            assert_eq!(ed.ocr.pending.len(), 1);
        }
    }

    /// The canvas puts each letter into the document as it is typed. Of a box
    /// that was read, the new text was not: that is said.
    #[test]
    fn typing_does_not_read_the_image_again() {
        for (hidden, says) in [
            (
                true,
                "1 item redacted (the text being typed was not checked)",
            ),
            // The panel says the number.
            (false, "The text being typed was not checked"),
        ] {
            let mut ed = marked_editor();
            ed.ocr.panel_hidden = hidden;
            let kind = ObjectKind::Text {
                rect: Rect::from_xywh(120.0, 60.0, 60.0, 20.0),
                text: "hi".into(),
            };
            let id = ed.tab_mut().unwrap().doc.add(kind, no_shadow());
            let job = start_redact(&mut ed);
            ed.begin_text_edit(id);
            if let Some(o) = ed.tab_mut().unwrap().doc.get_mut(id)
                && let ObjectKind::Text { text, .. } = &mut o.kind
            {
                *text = "hello".into();
            }
            answer(&mut ed, job);
            assert_eq!(said(&ed), says);
            assert_eq!(crate::redact_panel::is_shown(&mut ed), !hidden);
            assert!(!ed.ocr.is_busy());
        }
    }

    /// Three readings, each of an image changed meanwhile: it stops, and says
    /// that nothing is redacted.
    #[test]
    fn smart_redact_gives_up_on_an_image_that_keeps_changing() {
        let mut ed = marked_editor();
        let mut job = start_redact(&mut ed);
        for _ in 0..2 {
            ed.run("image.rotate", &json!({})).unwrap();
            answer(&mut ed, job);
            job = ed.ocr.pending.pop_front().expect("read again");
        }
        ed.run("image.rotate", &json!({})).unwrap();
        answer(&mut ed, job);
        assert!(!ed.ocr.is_busy());
        assert_eq!(total_blurs(&ed), 0);
        assert_eq!(
            said(&ed),
            "Nothing redacted, the image kept changing. Click Smart Redact again."
        );
    }

    /// No memory to read the changed image: said, and nothing redacted.
    #[test]
    fn a_changed_image_too_large_to_read_again_is_said() {
        let mut ed = Editor::default();
        ed.memory = || None;
        // Three copies are more than the memory check lets through unasked.
        ed.open(Document::new(RgbaImage::new(3000, 2000)), None);
        let job = start_redact(&mut ed);
        ed.run("image.rotate", &json!({})).unwrap();
        ed.memory = || {
            Some(peekture_engine::memory::MemoryStatus {
                available: 1 << 20,
                physical: 1 << 20,
                total: 8 << 30,
            })
        };
        answer(&mut ed, job);
        assert_eq!(total_blurs(&ed), 0);
        assert!(!ed.ocr.is_busy());
        let why = "Nothing redacted, the image changed. This needs";
        assert!(said(&ed).starts_with(why), "{}", said(&ed));
        assert_eq!(status(&ed), "", "not said twice");
    }

    /// The new reading goes to the worker in the frame that asks for it: with
    /// no card drawn (in the Library) no other frame may follow.
    #[test]
    fn a_changed_image_is_sent_to_be_read_again_at_once() {
        let ctx = Context::default();
        let mut ed = marked_editor();
        // The test is the worker.
        let (tx, jobs) = channel();
        let (answers, rx) = channel();
        ed.ocr.worker = Some(Worker { tx, rx });
        let opts = ed.ocr.redact.clone();
        smart_redact(&mut ed, &Style::default(), opts).unwrap();
        show(&ctx, &mut ed);
        let job = jobs.try_recv().expect("sent");
        ed.run("image.rotate", &json!({})).unwrap();
        answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        show(&ctx, &mut ed);
        let again = jobs.try_recv().expect("sent again in the same frame");
        assert_eq!((again.image.width(), again.image.height()), (100, 200));
        assert!(ed.ocr.is_busy());
        assert!(progress_text(&ed).is_some());
        answers.send(Msg::Done(again, Ok(email_line()))).unwrap();
        show(&ctx, &mut ed);
        assert_eq!(total_blurs(&ed), 1);
        assert!(!ed.ocr.is_busy());
    }

    /// A panic in the worker left Grab Text and Smart Redact busy until a
    /// restart. What it had done before is delivered, the job it had is given
    /// up, and those queued behind it go to a new worker.
    #[test]
    fn a_crashed_worker_is_replaced() {
        let ctx = Context::default();
        // Inside a frame: the Grab Text window is drawn.
        let show = |ed: &mut Editor| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(ui.ctx(), ed));
            out.textures_delta.clear();
        };
        let mut ed = editor(1);
        let (tx, jobs) = channel();
        let (answers, rx) = channel();
        ed.ocr.worker = Some(Worker { tx, rx });
        for width in 1..=3 {
            grab_text_image(&mut ed, RgbaImage::new(width, 1));
        }
        show(&mut ed);
        let first = jobs.try_recv().expect("sent");
        assert!(jobs.try_recv().is_err(), "one at a time");
        answers.send(Msg::Done(first, Ok(email_line()))).unwrap();
        show(&mut ed);
        assert_eq!(ed.ocr.result.as_deref(), Some("jane@example.com"));
        // The second is lost.
        let second = jobs.try_recv().expect("sent once the worker is free");
        assert_eq!(second.image.width(), 2);
        drop((answers, jobs, second));
        show(&mut ed);
        assert_eq!(ed.ocr.result.as_deref(), Some("jane@example.com"));
        assert_eq!(said(&ed), CRASHED);
        // The third went to a new worker.
        assert!(ed.ocr.pending.is_empty());
        assert!(ed.ocr.worker.is_some());
        assert!(ed.ocr.running.is_some());

        // The only job lost: free for the next at once.
        let mut ed = editor(1);
        let (tx, jobs) = channel();
        let (answers, rx) = channel();
        ed.ocr.worker = Some(Worker { tx, rx });
        let opts = ed.ocr.redact.clone();
        smart_redact(&mut ed, &Style::default(), opts.clone()).unwrap();
        show(&mut ed);
        assert!(ed.ocr.is_busy());
        drop((answers, jobs));
        show(&mut ed);
        assert!(!ed.ocr.is_busy());
        assert_eq!(progress_text(&ed), None);
        assert_eq!(said(&ed), CRASHED);

        // Its result sent before it stopped: that counts.
        let (tx, jobs) = channel();
        let (answers, rx) = channel();
        ed.ocr.worker = Some(Worker { tx, rx });
        smart_redact(&mut ed, &Style::default(), opts).unwrap();
        show(&mut ed);
        let job = jobs.try_recv().expect("sent");
        answers.send(Msg::Done(job, Ok(email_line()))).unwrap();
        drop((answers, jobs));
        show(&mut ed);
        assert_eq!(said(&ed), "1 item redacted");
        assert!(ed.ocr.worker.is_none() && !ed.ocr.is_busy());
    }

    /// Smart Redact looks through uncertain lines too, Grab Text does not show
    /// them.
    #[test]
    fn only_smart_redact_reads_uncertain_lines() {
        let mut ed = editor(1);
        let redact = start_redact(&mut ed).kind;
        assert_eq!(lines_for(&redact), Lines::All);
        assert_eq!(lines_for(&JobKind::GrabText), Lines::Certain);
    }

    /// Nobody may move the mouse after a panic: the worker asks for the frame
    /// that notices it, and not before its channel is closed.
    #[test]
    fn a_crashing_worker_wakes_the_window() {
        let ctx = Context::default();
        let (woken, wakes) = channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = woken.send(());
        });
        let w = spawn(&ctx, |jobs, _| {
            let _ = jobs.recv();
            panic!("a panic in the worker, as the test asks");
        })
        .unwrap();
        let mut ed = editor(1);
        w.tx.send(start_redact(&mut ed)).unwrap();
        ed.ocr.worker = Some(w);
        ed.show_redact_at(Step::Finding, false);
        let wait = std::time::Duration::from_secs(20);
        wakes.recv_timeout(wait).expect("a frame is asked for");
        show(&ctx, &mut ed);
        assert!(!ed.ocr.is_busy());
        assert_eq!(said(&ed), CRASHED);
    }
}
