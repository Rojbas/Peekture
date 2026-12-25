//! Grab Text (OCR) and Smart Redact.
//!
//! Recognition runs on a background thread that owns the (slow to load)
//! [`OcrEngine`]; the UI queues jobs and picks up results each frame. The
//! worker wakes the UI with `request_repaint` only when it has something
//! to report, so nothing repaints while idle.

use crate::editor::{Editor, props};
use crate::theme::Palette;
use egui::{Context, RichText, Ui};
use image::RgbaImage;
use peekture_doc::{Document, Object, ObjectKind, Pt, Rect, ShapeKind, Style};
use peekture_engine::ops;
use peekture_ocr::{Lines, ModelDirs, OcrEngine, RedactOptions, Step, TextLine};
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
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
}

/// How often Smart Redact reads an image that keeps changing meanwhile
/// before it gives up (`smart_redact_gives_up_on_an_image_that_keeps_changing`).
const MAX_READINGS: u8 = 3;

struct Job {
    kind: JobKind,
    image: RgbaImage,
    /// Document position of the image's top-left pixel.
    offset: Pt,
}

enum Msg {
    Progress(String),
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
    pub redact: RedactOptions,
    /// The panel's Redact button was clicked: the app runs the
    /// `image.redact` command after the side panel, as a button is a command.
    pub redact_clicked: bool,
    /// Open the Smart Redact options when the Blur panel is next drawn.
    pub show_redact: bool,
    worker: Option<Worker>,
    /// Jobs waiting to be sent to the worker, oldest first. They stay here
    /// until it is free: what it holds is lost if it panics
    /// (`a_crashed_worker_is_replaced`).
    pending: VecDeque<Job>,
    /// Jobs sent to the worker and not done yet: one at most.
    in_flight: usize,
    /// Progress text while a job is running.
    busy: Option<String>,
    /// A Smart Redact result waiting for the edit in progress to end (see
    /// [`settle_held`]). One at most: Smart Redact does not start while busy.
    held: Option<(Job, Result<Vec<TextLine>, String>)>,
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
                addresses: true,
                ..Default::default()
            },
            redact_clicked: false,
            show_redact: false,
            worker: None,
            pending: VecDeque::new(),
            in_flight: 0,
            busy: None,
            held: None,
            result: None,
            focus_result: false,
        }
    }
}

impl OcrUi {
    pub fn is_busy(&self) -> bool {
        self.in_flight > 0 || !self.pending.is_empty() || self.held.is_some()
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
        ed.set_status("Text recognition is already running");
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
    ed.ocr.pending.push_back(Job {
        kind: JobKind::GrabText,
        image,
        offset,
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
    });
}

/// Smart Redact on the capture shown: queues its text to be read; the
/// result blurs what `opts` finds, in `style` or stronger ([`hiding`]). Says
/// why when it cannot start.
pub fn smart_redact(ed: &mut Editor, style: &Style, opts: RedactOptions) -> Result<(), String> {
    if !opts.any() {
        return Err("Smart Redact: choose what to look for first".into());
    }
    if ed.ocr.is_busy() {
        return Err("Text recognition is already running".into());
    }
    // Whole boxes: an ellipse leaves the ends of the text readable
    // (`smart_redact_covers_whole_boxes`).
    let style = Style {
        shape: ShapeKind::Rectangle,
        ..style.clone()
    };
    read_to_redact(ed, style, opts, 1)
}

/// Queues the text of the capture shown to be read for Smart Redact, for the
/// `reading`th time. Says why when it cannot.
fn read_to_redact(
    ed: &mut Editor,
    style: Style,
    opts: RedactOptions,
    reading: u8,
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
        })),
        image,
        offset,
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

fn spawn_worker(ctx: &Context, models: ModelDirs) -> std::io::Result<Worker> {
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
        let eng = match engine.take() {
            Some(e) => e,
            None => match OcrEngine::load_watched(models, &mut |step| {
                answers.send(Msg::Progress(step_text(step)));
                ControlFlow::Continue(())
            }) {
                Ok(e) => e,
                Err(e) => {
                    log::error!("OCR unavailable: {e}");
                    answers.send(Msg::Done(job, Err(e.to_string())));
                    continue;
                }
            },
        };
        answers.send(Msg::Progress("Recognizing text…".into()));
        let res = eng
            .recognize_watched(&job.image, lines_for(&job.kind), &mut |_| {
                ControlFlow::Continue(())
            })
            .map_err(|e| e.to_string());
        engine = Some(eng);
        answers.send(Msg::Done(job, res));
    }
}

/// What the status bar says while the engine is made ready.
fn step_text(step: Step) -> String {
    match step {
        Step::Downloading { done, total } => format!(
            "Downloading text recognition ({} of {} MB)…",
            done / 1_000_000,
            total / 1_000_000
        ),
        _ => "Preparing text recognition…".into(),
    }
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

/// Per-frame: collect results, dispatch queued jobs, show the Grab Text window.
pub fn show(ctx: &Context, ed: &mut Editor) {
    while let Some(w) = &ed.ocr.worker {
        match w.rx.try_recv() {
            Ok(Msg::Progress(p)) => ed.ocr.busy = Some(p),
            Ok(Msg::Done(job, res)) => {
                ed.ocr.in_flight = ed.ocr.in_flight.saturating_sub(1);
                if ed.ocr.in_flight == 0 {
                    ed.ocr.busy = None;
                }
                deliver(ed, job, res);
            }
            Err(TryRecvError::Empty) => break,
            // After all it sent. It panicked, and the job it had is gone:
            // left as it was, Grab Text and Smart Redact were busy until a
            // restart. `dispatch` starts a new one for the next job; the
            // lost one is not tried again, as it may panic again.
            Err(TryRecvError::Disconnected) => {
                log::error!("OCR worker stopped");
                ed.ocr.worker = None;
                ed.ocr.busy = None;
                if std::mem::take(&mut ed.ocr.in_flight) > 0 {
                    ed.set_status(CRASHED);
                }
            }
        }
    }
    settle_held(ed);
    // After the results: one that has its image read again queues that here,
    // and nothing asks for another frame to send it in
    // (`a_changed_image_is_sent_to_be_read_again_at_once`).
    dispatch(ctx, ed);
    result_window(ctx, ed);
}

/// Send the next job to the worker if it is free, starting it if there is none.
fn dispatch(ctx: &Context, ed: &mut Editor) {
    while ed.ocr.in_flight == 0
        && let Some(job) = ed.ocr.pending.pop_front()
    {
        let w = match ed.ocr.worker.take() {
            Some(w) => w,
            None => match spawn_worker(ctx, ed.ocr.models.clone()) {
                Ok(w) => w,
                Err(e) => {
                    log::error!("OCR worker: {e}");
                    ed.ocr.pending.clear();
                    ed.set_status("Text recognition could not be started");
                    return;
                }
            },
        };
        let w = ed.ocr.worker.insert(w);
        if ed.ocr.busy.is_none() {
            let first = !ed.ocr.models.present();
            ed.ocr.busy = Some(if first {
                "Preparing text recognition…".into()
            } else {
                "Recognizing text…".into()
            });
        }
        if w.tx.send(job).is_err() {
            ed.ocr.worker = None;
            ed.ocr.busy = None;
            ed.set_status(CRASHED);
            continue;
        }
        ed.ocr.in_flight = 1;
    }
}

/// What the spinner says while a Smart Redact result waits.
const WAITING: &str = "Smart Redact waits for the edit in progress to end";

/// A finished job: a Smart Redact result waits for [`settle_held`]; Grab
/// Text (which does not change the document) shows at once.
fn deliver(ed: &mut Editor, job: Job, res: Result<Vec<TextLine>, String>) {
    match job.kind {
        // Its image is not used any more: it goes while the result waits.
        JobKind::Redact(_) => {
            let job = Job {
                image: RgbaImage::new(0, 0),
                ..job
            };
            ed.ocr.held = Some((job, res));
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
fn settle_held(ed: &mut Editor) {
    let waits = !matches!(ed.drag, crate::editor::Drag::None) || ed.style_edit_before.is_some();
    if ed.ocr.held.is_none() || waits {
        return;
    }
    if let Some((job, res)) = ed.ocr.held.take() {
        finish(ed, job, res);
    }
}

/// What the status-bar spinner says: the progress of the job running (a
/// Grab Text from the Capture program may run while a result is held), else
/// that a Smart Redact result waits. Kept apart from the worker's progress,
/// which it hid, and outlived the wait (`the_spinner_says_what_runs`).
fn spinner_text(ocr: &OcrUi) -> Option<&str> {
    ocr.busy
        .as_deref()
        .or(ocr.held.is_some().then_some(WAITING))
}

fn finish(ed: &mut Editor, job: Job, res: Result<Vec<TextLine>, String>) {
    let lines = match res {
        Ok(l) => l,
        Err(e) => {
            ed.set_status(format!("Text recognition failed: {e}"));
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
                opts,
                seen,
                reading,
            } = *redact;
            if ed.tab().map(|t| t.id) != Some(tab) {
                ed.set_status(if ed.tabs.iter().any(|t| t.id == tab) {
                    "Smart Redact: another capture is shown, nothing redacted"
                } else {
                    "Smart Redact: the capture was closed, nothing redacted"
                });
                return;
            }
            let Some(doc) = ed.doc() else {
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
                let status = if reading >= MAX_READINGS {
                    "Smart Redact: nothing redacted, the image kept changing. \
                     Click Redact again."
                        .to_string()
                } else {
                    match read_to_redact(ed, style, opts, reading.saturating_add(1)) {
                        Ok(()) => "Smart Redact: the image changed, reading it again".to_string(),
                        Err(e) => {
                            format!("Smart Redact: nothing redacted, the image changed. {e}")
                        }
                    }
                };
                ed.set_status(status);
                return;
            }
            let found: Vec<Rect> = peekture_ocr::find_redactions(&lines, &opts)
                .into_iter()
                .map(|r| r.translate(job.offset).expand(2.0))
                .collect();
            // Each as strong as its text needs, whole: also where the image
            // cuts it off.
            let blurs: Vec<_> = found
                .into_iter()
                .map(|r| (r.intersect(&bounds), hiding(&style, r.height())))
                .filter(|(r, _)| !r.is_empty())
                .map(|(rect, style)| (ObjectKind::Blur { rect }, style))
                .collect();
            let n = blurs.len();
            if n > 0 {
                ed.add_objects("Smart Redact", blurs);
            }
            let mut said = match n {
                0 => "Smart Redact: nothing found to redact".to_string(),
                1 => "Smart Redact: redacted 1 item".to_string(),
                n => format!("Smart Redact: redacted {n} items"),
            };
            if unread {
                said.push_str(" (the text being typed was not checked)");
            }
            ed.set_status(said);
        }
    }
}

/// `style`, the Blur tool's, but at [`MAX_BLUR`] or more, whatever the tool's
/// strength is: weaker ones leave text readable. Larger still for text so large that
/// this would not hide it, in a box `height` high
/// (`smart_redact_hides_text_whatever_the_strength`).
fn hiding(style: &Style, height: f32) -> Style {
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
                copied = Some(arboard::Clipboard::new().and_then(|mut c| c.set_text(text.clone())));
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

/// Spinner + progress text for the status bar while OCR runs.
pub fn status_ui(ui: &mut Ui, ed: &Editor) {
    if let Some(p) = spinner_text(&ed.ocr) {
        ui.add(egui::Spinner::new());
        ui.label(RichText::new(p).color(Palette::get(ui.ctx()).text_dim));
    }
}

/// Tool Properties of the Grab Text tool.
pub fn grab_text_panel(ui: &mut Ui, ed: &mut Editor) {
    ui.label(
        "Drag over the image to recognize the text in that area, or click to read the whole image.",
    );
    ui.add_space(6.0);
    let busy = ed.ocr.is_busy();
    if ui
        .add_enabled(
            !busy && ed.active.is_some(),
            egui::Button::new("Grab text from whole image"),
        )
        .clicked()
    {
        grab_text(ed, None);
    }
    models_note(ui, ed);
}

fn models_note(ui: &mut Ui, ed: &Editor) {
    if !ed.ocr.models.present() {
        ui.add_space(4.0);
        ui.label(
            RichText::new("The first use downloads the text recognition models (about 31 MB).")
                .small()
                .color(Palette::get(ui.ctx()).text_dim),
        );
    }
}

/// Lines the Smart Redact custom text box grows to before it scrolls.
const CUSTOM_ROWS: f32 = 8.0;

/// The options of Smart Redact, over its button: find sensitive text and
/// cover it with blur objects in the Blur tool's style.
pub fn smart_redact_popup(button: &egui::Response, ed: &mut Editor, can: bool) {
    let ctx = &button.ctx;
    // Asked for by the menu: not in the frame of a click, which would close
    // it again as a click beside it.
    if ed.ocr.show_redact {
        if ctx.input(|i| i.pointer.any_click()) {
            ctx.request_repaint();
        } else {
            ed.ocr.show_redact = false;
            if can {
                egui::Popup::open_id(ctx, egui::Popup::default_response_id(button));
            }
        }
    }
    // Not a menu, whose buttons look like plain text.
    egui::Popup::from_toggle_button_response(button)
        .align(egui::RectAlign::TOP)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(button.rect.width());
            smart_redact_options(ui, ed);
        });
}

fn smart_redact_options(ui: &mut Ui, ed: &mut Editor) {
    ui.label("Find in the image and blur:");
    let o = &mut ed.ocr.redact;
    crate::theme::checkbox(ui, &mut o.emails, "Email addresses");
    crate::theme::checkbox(ui, &mut o.phones, "Phone numbers");
    crate::theme::checkbox(ui, &mut o.addresses, "Postal addresses");
    crate::theme::checkbox(ui, &mut o.cards, "Credit card numbers");
    crate::theme::checkbox(ui, &mut o.ips, "IP addresses");
    crate::theme::checkbox(ui, &mut o.urls, "URLs");
    let label = ui.label("Custom text (whole words, one per line or comma-separated):");
    // A framed box that grows a line at a time as entries are added, up to
    // `CUSTOM_ROWS` lines, then scrolls.
    // Text rows are whole pixels high: round the same way, or eight lines
    // overflow the box by a fraction of a pixel and show a scroll bar.
    let ppp = ui.ctx().pixels_per_point();
    let line = ((ui.text_style_height(&egui::TextStyle::Body)
        + ui.spacing().extra_text_line_spacing)
        * ppp)
        .ceil()
        / ppp;
    let most = line * CUSTOM_ROWS;
    let (fill, border) = props::field_colors(ui);
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(2)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("smart-redact-custom")
                .max_height(most)
                // A scroll area takes no more than what is left of the panel
                // it is in, and this section is at the bottom of the side
                // panel: without this it stopped growing at three lines. The
                // side panel scrolls.
                .min_scrolled_height(most)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut o.keywords)
                            .hint_text("e.g. password\nProject X")
                            .desired_rows(2)
                            .frame(egui::Frame::NONE)
                            .margin(egui::Margin::ZERO)
                            .desired_width(ui.available_width()),
                    )
                    .labelled_by(label.id);
                });
        });
    ui.add_space(4.0);
    let can = o.any() && !ed.ocr.is_busy() && ed.active.is_some();
    if ui.add_enabled(can, egui::Button::new("Redact")).clicked() {
        ed.ocr.redact_clicked = true;
        ui.close();
    }
    models_note(ui, ed);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Drag;
    use peekture_doc::{BlurMode, Color};
    use peekture_ocr::Word;
    use serde_json::json;

    /// An editor with one 200 × 100 capture per entry, the first active.
    fn editor(captures: usize) -> Editor {
        let mut ed = Editor::default();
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
                let opaque = Color::rgb(10, 20, 30);
                assert!(objects.iter().all(|o| o.style.fill == opaque));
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
        assert_eq!(status(&ed), "Smart Redact: redacted 1 item");
    }

    /// Closing a capture while its text is read moves the tabs after it: the
    /// result was applied to whichever capture took its place.
    #[test]
    fn a_redact_result_for_a_closed_capture_is_dropped() {
        // [A, B], A redacted, A closed: B takes its place.
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        ed.close(0);
        assert_eq!(ed.active, Some(0));
        finish(&mut ed, job, Ok(email_line()));
        let t = ed.tab().unwrap();
        assert_eq!(blurs(&t.doc), 0);
        assert!(!t.history.can_undo());
        assert_eq!(
            status(&ed),
            "Smart Redact: the capture was closed, nothing redacted"
        );

        // [A, B, C], B redacted, B closed: C takes its place.
        let mut ed = editor(3);
        ed.activate(1);
        let job = start_redact(&mut ed);
        ed.close(1);
        assert_eq!(ed.active, Some(1));
        finish(&mut ed, job, Ok(email_line()));
        assert!(ed.tabs.iter().all(|t| blurs(&t.doc) == 0));

        // A capture that is only hidden is not redacted either (the result
        // only goes to the capture shown).
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        ed.activate(1);
        finish(&mut ed, job, Ok(email_line()));
        assert!(ed.tabs.iter().all(|t| blurs(&t.doc) == 0));
        assert_eq!(
            status(&ed),
            "Smart Redact: another capture is shown, nothing redacted"
        );

        // The only capture closed.
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        ed.close(0);
        finish(&mut ed, job, Ok(email_line()));
        assert_eq!(
            status(&ed),
            "Smart Redact: the capture was closed, nothing redacted"
        );

        // Switched away and back: the result is for the capture shown.
        let mut ed = editor(2);
        let job = start_redact(&mut ed);
        ed.activate(1);
        ed.activate(0);
        finish(&mut ed, job, Ok(email_line()));
        assert_eq!(blurs(&ed.tab().unwrap().doc), 1);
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
        assert_eq!(spinner_text(&ed.ocr), Some(WAITING));
        settle_held(&mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 1, "still waiting");
        // Released.
        ed.drag = Drag::None;
        ed.commit("Add Blur", d0);
        settle_held(&mut ed);
        assert!(!ed.ocr.is_busy());
        assert_eq!(spinner_text(&ed.ocr), None);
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
    /// for the box to close, the spinner repainting every frame.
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
        assert_eq!(spinner_text(&ed.ocr), None);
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
    /// run: the spinner shows its progress, and goes on showing it (not the
    /// wait) once the result is applied.
    #[test]
    fn the_spinner_says_what_runs() {
        let mut ed = editor(1);
        let job = start_redact(&mut ed);
        let d0 = start_drawing(&mut ed);
        deliver(&mut ed, job, Ok(email_line()));
        // A Grab Text job sent to the worker meanwhile.
        ed.ocr.in_flight = 1;
        ed.ocr.busy = Some("Recognizing text…".into());
        settle_held(&mut ed);
        assert_eq!(spinner_text(&ed.ocr), Some("Recognizing text…"));
        ed.drag = Drag::None;
        ed.commit("Add Blur", d0);
        settle_held(&mut ed);
        assert_eq!(blurs(ed.doc().unwrap()), 2);
        assert_eq!(spinner_text(&ed.ocr), Some("Recognizing text…"));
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
            assert_eq!(
                status(&ed),
                "Smart Redact: the image changed, reading it again",
                "{change}"
            );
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
        assert_eq!(status(&ed), "Smart Redact: redacted 1 item");
        assert!(!ed.ocr.is_busy());

        let pixels = Arc::new(RgbaImage::new(4, 4));
        for kind in [
            ObjectKind::Magnify { rect },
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
        let mut ed = marked_editor();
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
        assert_eq!(
            status(&ed),
            "Smart Redact: redacted 1 item (the text being typed was not checked)"
        );
        assert!(!ed.ocr.is_busy());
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
            status(&ed),
            "Smart Redact: nothing redacted, the image kept changing. Click Redact again."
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
        let said = "Smart Redact: nothing redacted, the image changed. This needs";
        assert!(status(&ed).starts_with(said), "{}", status(&ed));
    }

    /// The new reading goes to the worker in the frame that asks for it: with
    /// no spinner drawn (in the Library) no other frame may follow.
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
        assert!(spinner_text(&ed.ocr).is_some());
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
        // No folder can be made there, so the new worker downloads nothing.
        ed.ocr.models.downloaded = std::env::current_exe().unwrap();
        drop((answers, jobs, second));
        show(&mut ed);
        assert_eq!(ed.ocr.result.as_deref(), Some("jane@example.com"));
        assert_eq!(status(&ed), CRASHED);
        // The third went to a new worker.
        assert!(ed.ocr.pending.is_empty());
        assert!(ed.ocr.worker.is_some());
        assert_eq!(ed.ocr.in_flight, 1);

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
        assert_eq!(spinner_text(&ed.ocr), None);
        assert_eq!(status(&ed), CRASHED);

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
        assert_eq!(status(&ed), "Smart Redact: redacted 1 item");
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
        ed.ocr.in_flight = 1;
        let wait = std::time::Duration::from_secs(20);
        wakes.recv_timeout(wait).expect("a frame is asked for");
        show(&ctx, &mut ed);
        assert!(!ed.ocr.is_busy());
        assert_eq!(status(&ed), CRASHED);
    }
}
