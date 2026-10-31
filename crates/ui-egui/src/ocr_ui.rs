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
use snapcraft_doc::{ObjectKind, Pt, Rect, Style};
use snapcraft_engine::ops;
use snapcraft_ocr::{OcrEngine, RedactOptions, TextLine};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

enum JobKind {
    GrabText,
    Redact {
        tab: usize,
        style: Style,
        opts: RedactOptions,
    },
}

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
    /// Where the models are downloaded to (`Paths.root/models`).
    pub models_dir: PathBuf,
    pub redact: RedactOptions,
    worker: Option<Worker>,
    /// Job waiting to be sent to the worker (queued from places without a `Context`).
    pending: Option<Job>,
    /// Progress text while a job is running.
    busy: Option<String>,
    /// Recognized text shown in the Grab Text window.
    result: Option<String>,
    focus_result: bool,
}

impl Default for OcrUi {
    fn default() -> Self {
        Self {
            models_dir: PathBuf::from("models"),
            redact: RedactOptions {
                emails: true,
                phones: true,
                cards: true,
                ..Default::default()
            },
            worker: None,
            pending: None,
            busy: None,
            result: None,
            focus_result: false,
        }
    }
}

impl OcrUi {
    pub fn is_busy(&self) -> bool {
        self.busy.is_some() || self.pending.is_some()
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
    let Some((image, offset)) = region_image(ed, rect) else {
        return;
    };
    ed.ocr.pending = Some(Job {
        kind: JobKind::GrabText,
        image,
        offset,
    });
}

fn smart_redact(ed: &mut Editor, style: &Style) {
    if ed.ocr.is_busy() {
        return;
    }
    let (Some(tab), Some((image, offset))) = (ed.active, region_image(ed, None)) else {
        return;
    };
    let kind = JobKind::Redact {
        tab,
        style: style.clone(),
        opts: ed.ocr.redact.clone(),
    };
    ed.ocr.pending = Some(Job {
        kind,
        image,
        offset,
    });
}

fn spawn_worker(ctx: &Context, models_dir: PathBuf) -> std::io::Result<Worker> {
    let (job_tx, job_rx) = channel::<Job>();
    let (msg_tx, msg_rx) = channel::<Msg>();
    let ctx = ctx.clone();
    std::thread::Builder::new()
        .name("snapcraft-ocr".into())
        .spawn(move || {
            let send = |m: Msg| {
                let _ = msg_tx.send(m);
                ctx.request_repaint();
            };
            let mut engine: Option<OcrEngine> = None;
            for job in job_rx {
                if engine.is_none() {
                    match OcrEngine::load_with_progress(&models_dir, &mut |m| {
                        send(Msg::Progress(m.into()))
                    }) {
                        Ok(e) => engine = Some(e),
                        Err(e) => {
                            log::error!("OCR unavailable: {e}");
                            send(Msg::Done(job, Err(e.to_string())));
                            continue;
                        }
                    }
                }
                let Some(eng) = &engine else { continue };
                send(Msg::Progress("Recognizing text…".into()));
                let res = eng.recognize(&job.image).map_err(|e| e.to_string());
                send(Msg::Done(job, res));
            }
        })?;
    Ok(Worker {
        tx: job_tx,
        rx: msg_rx,
    })
}

/// Per-frame: dispatch queued jobs, collect results, show the Grab Text window.
pub fn show(ctx: &Context, ed: &mut Editor) {
    if let Some(job) = ed.ocr.pending.take() {
        let dir = ed.ocr.models_dir.clone();
        let w = match ed.ocr.worker.take() {
            Some(w) => w,
            None => match spawn_worker(ctx, dir) {
                Ok(w) => w,
                Err(e) => {
                    log::error!("OCR worker: {e}");
                    ed.set_status("Text recognition could not be started");
                    return;
                }
            },
        };
        let w = ed.ocr.worker.insert(w);
        let first = !snapcraft_ocr::models_present(&ed.ocr.models_dir);
        ed.ocr.busy = Some(if first {
            "Preparing text recognition…".into()
        } else {
            "Recognizing text…".into()
        });
        if w.tx.send(job).is_err() {
            ed.ocr.worker = None;
            ed.ocr.busy = None;
            ed.set_status("Text recognition stopped unexpectedly");
        }
    }
    let msgs: Vec<Msg> = ed
        .ocr
        .worker
        .as_ref()
        .map(|w| w.rx.try_iter().collect())
        .unwrap_or_default();
    for m in msgs {
        match m {
            Msg::Progress(p) => ed.ocr.busy = Some(p),
            Msg::Done(job, res) => {
                ed.ocr.busy = None;
                finish(ed, job, res);
            }
        }
    }
    result_window(ctx, ed);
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
            ed.ocr.result = Some(snapcraft_ocr::lines_to_text(&lines));
            ed.ocr.focus_result = true;
        }
        JobKind::Redact { tab, style, opts } => {
            if ed.active != Some(tab) {
                ed.set_status("Smart Redact: the capture changed, nothing redacted");
                return;
            }
            let Some(bounds) = ed.doc().map(|d| d.bounds()) else {
                return;
            };
            let rects: Vec<Rect> = snapcraft_ocr::find_redactions(&lines, &opts)
                .into_iter()
                .map(|r| r.translate(job.offset).expand(2.0).intersect(&bounds))
                .filter(|r| !r.is_empty())
                .collect();
            let n = rects.len();
            if n > 0 {
                ed.edit("Smart Redact", |d| {
                    for r in rects {
                        d.add(ObjectKind::Blur { rect: r }, style.clone());
                    }
                });
            }
            ed.set_status(match n {
                0 => "Smart Redact: nothing found to redact".to_string(),
                1 => "Smart Redact: redacted 1 item".to_string(),
                n => format!("Smart Redact: redacted {n} items"),
            });
        }
    }
}

fn result_window(ctx: &Context, ed: &mut Editor) {
    let Some(text) = &mut ed.ocr.result else {
        return;
    };
    let mut close = false;
    let mut copied = None;
    let focus = std::mem::take(&mut ed.ocr.focus_result);
    let modal = egui::Modal::new(egui::Id::new("snapcraft-grab-text")).show(ctx, |ui| {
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
    if let Some(p) = &ed.ocr.busy {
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
    if !snapcraft_ocr::models_present(&ed.ocr.models_dir) {
        ui.add_space(4.0);
        ui.label(
            RichText::new("The first use downloads the text recognition models (about 31 MB).")
                .small()
                .color(Palette::get(ui.ctx()).text_dim),
        );
    }
}

/// "Smart Redact" section of the Blur tool's properties: find sensitive
/// text and cover it with blur objects in the current style.
pub fn smart_redact_panel(ui: &mut Ui, ed: &mut Editor, style: &Style) {
    ui.add_space(8.0);
    props::header(
        ui,
        "Smart Redact",
        Some("Find text in the image and blur it automatically."),
    );
    let o = &mut ed.ocr.redact;
    crate::theme::checkbox(ui, &mut o.emails, "Email addresses");
    crate::theme::checkbox(ui, &mut o.phones, "Phone numbers");
    crate::theme::checkbox(ui, &mut o.cards, "Credit card numbers");
    crate::theme::checkbox(ui, &mut o.ips, "IP addresses");
    crate::theme::checkbox(ui, &mut o.urls, "URLs");
    ui.label("Custom text (comma-separated):");
    ui.add(
        egui::TextEdit::singleline(&mut o.keywords)
            .hint_text("e.g. password, Project X")
            .desired_width(ui.available_width()),
    );
    ui.add_space(4.0);
    let can = o.any() && !ed.ocr.is_busy() && ed.active.is_some();
    if ui.add_enabled(can, egui::Button::new("Redact")).clicked() {
        smart_redact(ed, style);
    }
    models_note(ui, ed);
}

impl Editor {
    /// Shows `text` in the Grab Text result window, as after a recognition
    /// (used by the snapshot example and tests).
    pub fn show_grab_text_result(&mut self, text: impl Into<String>) {
        self.ocr.result = Some(text.into());
    }
}
