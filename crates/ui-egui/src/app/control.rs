//! The control channel: other programs (agents, test scripts) drive the
//! running app with JSON requests.
//!
//! This part does not know about sockets: a transport (TCP in the desktop
//! app, a plain channel in tests) sends [`ControlRequest`]s, the UI thread
//! handles them between frames and answers on the request's reply channel.
//! Commands run as [`Caller::Control`], so they only touch files inside the
//! allowed folders.
//!
//! Methods:
//! - `app.commands`: every command, with whether it is available now
//! - `app.execute {command, params?}`: run a command (never opens a dialog)
//! - `ui.inspect`: view, tool, open captures, selection, zoom, dialog, status,
//!   what the text recognition card says
//! - `ui.screenshot {path?}`: the window as a PNG (default
//!   `<data>/automation/screenshot.png`); replies with the path
//! - `ui.move {x, y}`, `ui.click {x, y, button?, count?}`,
//!   `ui.key {key, ctrl?, shift?, alt?}`, `ui.type {text}`: synthetic input in
//!   window points; the reply comes once the app has handled it

use super::commands::{Caller, catalogue, within_roots};
use super::{Dialog, PeektureApp};
use crate::editor::panels::RightTab;
use crate::editor::toolbar::MainView;
use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, ViewportCommand};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

/// The answer to one request: a JSON result or an error message.
pub type ControlReply = Result<Value, String>;

pub struct ControlRequest {
    pub method: String,
    pub params: Value,
    pub reply: Sender<ControlReply>,
}

/// How long a screenshot may take before the request fails.
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(10);
/// Most clicks one `ui.click` may make.
const MAX_CLICKS: u64 = 3;
/// Longest text one `ui.type` may type.
const MAX_TYPED: usize = 10_000;

pub(super) struct ControlState {
    rx: Receiver<ControlRequest>,
    /// Synthetic input still to deliver, one entry per frame.
    input: VecDeque<Vec<Event>>,
    /// Waiting for the input above to be handled.
    input_reply: Option<Sender<ControlReply>>,
    /// The frame count when the last synthetic input was delivered.
    delivered_at: u64,
    frame: u64,
    /// This frame carries synthetic input.
    delivering: bool,
    shots: Vec<(PathBuf, Sender<ControlReply>, Instant)>,
}

impl PeektureApp {
    /// Accept control requests from `rx`. Commands may then use files in
    /// the Library, `<data>/automation` and `extra_roots`; returns those
    /// folders.
    pub fn enable_control(
        &mut self,
        rx: Receiver<ControlRequest>,
        extra_roots: Vec<PathBuf>,
    ) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        for dir in [self.paths.library_dir(), self.automation_dir()]
            .into_iter()
            .chain(extra_roots)
        {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::warn!("control root {}: {e}", dir.display());
            }
            match dir.canonicalize() {
                Ok(d) => roots.push(d),
                Err(e) => log::warn!("control root {}: {e}", dir.display()),
            }
        }
        self.control_roots = roots.clone();
        self.control = Some(ControlState {
            rx,
            input: VecDeque::new(),
            input_reply: None,
            delivered_at: 0,
            frame: 0,
            delivering: false,
            shots: Vec::new(),
        });
        roots
    }

    /// The events of this frame include synthetic input from the control
    /// channel: what they trigger is treated as a remote call.
    pub(super) fn synthetic_input(&self) -> bool {
        self.control.as_ref().is_some_and(|c| c.delivering)
    }

    fn automation_dir(&self) -> PathBuf {
        self.paths.root.join("automation")
    }

    /// Deliver queued synthetic input (from `eframe::App::raw_input_hook`).
    pub fn control_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        let Some(c) = &mut self.control else { return };
        c.delivering = false;
        if let Some(events) = c.input.pop_front() {
            c.delivering = true;
            raw.events.extend(events);
            c.delivered_at = c.frame;
            ctx.request_repaint();
        }
    }

    /// Answer what is due and handle new requests; called every frame.
    pub(super) fn poll_control(&mut self, ctx: &Context) {
        let Some(c) = &mut self.control else { return };
        c.frame += 1;
        // Screenshots arrive as events some frames after they were asked for.
        let images: Vec<std::sync::Arc<egui::ColorImage>> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| match e {
                    Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
                .collect()
        });
        if let Some(img) = images.last() {
            for (path, reply, _) in c.shots.drain(..) {
                let _ = reply.send(save_png(img, &path).map(|()| json!({ "path": path })));
            }
        }
        c.shots.retain(|(_, reply, at)| {
            let late = at.elapsed() > SCREENSHOT_TIMEOUT;
            if late {
                let _ = reply.send(Err(
                    "timeout: the window did not draw a frame (minimized or hidden?)".into(),
                ));
            }
            !late
        });
        // Input is handled in the frame it is delivered; answer the frame after.
        if c.input.is_empty()
            && c.frame > c.delivered_at + 1
            && let Some(reply) = c.input_reply.take()
        {
            let _ = reply.send(Ok(Value::Null));
        }
        if !c.input.is_empty() || c.input_reply.is_some() || !c.shots.is_empty() {
            ctx.request_repaint();
            // One request at a time while input is on its way, so a following
            // request sees its effect.
            if c.input_reply.is_some() {
                return;
            }
        }
        // After a request that delivers input, the rest wait in the channel.
        while let Some(req) = self.control.as_ref().and_then(|c| c.rx.try_recv().ok()) {
            self.handle_request(ctx, req);
            if self
                .control
                .as_ref()
                .is_some_and(|c| c.input_reply.is_some())
            {
                break;
            }
        }
    }

    fn handle_request(&mut self, ctx: &Context, req: ControlRequest) {
        let ControlRequest {
            method,
            params,
            reply,
        } = req;
        let out = match method.as_str() {
            "app.commands" => Ok(self.list_commands()),
            "app.execute" => self.execute(ctx, &params),
            "ui.inspect" => Ok(self.inspect(ctx)),
            "ui.screenshot" => match self.screenshot(ctx, &params) {
                Ok(()) => {
                    if let Some(c) = &mut self.control
                        && let Some(path) = shot_path(&params, &self.paths.root)
                    {
                        c.shots.push((path, reply, Instant::now()));
                    }
                    return;
                }
                Err(e) => Err(e),
            },
            "ui.move" | "ui.click" | "ui.key" | "ui.type" => match input_events(&method, &params) {
                Ok(frames) => {
                    if let Some(c) = &mut self.control {
                        c.input.extend(frames);
                        c.input_reply = Some(reply);
                        ctx.request_repaint();
                    }
                    return;
                }
                Err(e) => Err(e),
            },
            other => Err(format!("unknown method “{other}”")),
        };
        let _ = reply.send(out);
    }

    fn execute(&mut self, ctx: &Context, p: &Value) -> ControlReply {
        let id = p
            .get("command")
            .and_then(Value::as_str)
            .ok_or("missing “command”")?;
        let params = p.get("params").cloned().unwrap_or(Value::Null);
        self.run_as(ctx, id, &params, Caller::Control)
            .map_err(|e| e.to_string())
    }

    fn list_commands(&mut self) -> Value {
        let entries = catalogue();
        let list: Vec<Value> = entries
            .iter()
            .map(|e| {
                let enabled = self.command_enabled(e.id);
                json!({
                    "id": e.id,
                    "label": e.label,
                    "menu": e.menu,
                    "keys": e.keys,
                    "params": e.params,
                    "enabled": enabled.is_ok(),
                    "disabledReason": enabled.err(),
                })
            })
            .collect();
        Value::Array(list)
    }

    fn inspect(&self, ctx: &Context) -> Value {
        let ed = &self.editor;
        let tabs: Vec<Value> = ed
            .tabs
            .iter()
            .map(|t| {
                json!({
                    "title": t.title(),
                    "path": t.path,
                    "dirty": t.unsaved(),
                    "width": t.doc.width(),
                    "height": t.doc.height(),
                    "objects": t.doc.objects.len(),
                })
            })
            .collect();
        let dialog = self.dialog.as_ref().map(|d| match d {
            Dialog::Resize { .. } => "resize",
            Dialog::Canvas { .. } => "canvasSize",
            Dialog::About => "about",
            Dialog::Updates => "updates",
            Dialog::Shortcuts => "shortcuts",
            Dialog::CustomizeToolbar => "customizeToolbar",
            Dialog::Preferences(_) => "preferences",
            Dialog::Message(_) => "message",
            Dialog::Rename { .. } => "rename",
            Dialog::NewImage { .. } => "newImage",
            Dialog::Recover => "recover",
            Dialog::ConfirmExit => "confirmExit",
            Dialog::ConfirmClose(_) => "confirmClose",
            Dialog::AskEach(_) => "askEach",
            Dialog::ConfirmDelete(_) => "confirmDelete",
            Dialog::SlowWork(_) => "slowWork",
        });
        let message = match &self.dialog {
            Some(Dialog::Message(m)) => Some(m.as_str()),
            Some(Dialog::SlowWork(w)) => Some(w.message.as_str()),
            _ => None,
        };
        let status = ed
            .status
            .as_ref()
            .filter(|(_, at)| at.elapsed().as_secs() < 4)
            .map(|(m, _)| m.as_str());
        let screen = ctx.content_rect();
        json!({
            "view": match self.view {
                MainView::Editor => "editor",
                MainView::Library => "library",
            },
            "window": { "width": screen.width(), "height": screen.height() },
            "capturing": self.capture.overlay_active(),
            "tool": ed.tool.name(),
            "tabs": tabs,
            "active": ed.active,
            "selection": ed.selection(),
            "everythingSelected": ed.everything_selected(),
            "zoomPercent": ed.tab().map(|t| (t.view.zoom * 100.0).round()),
            "sidePanel": match self.right_tab {
                RightTab::Effects => "effects",
                RightTab::Properties => "properties",
            },
            "dialog": dialog,
            "message": message,
            "status": status,
            "textRecognition": crate::ocr_ui::says(ed),
            "undo": ed.tab().and_then(|t| t.history.undo_label()),
            "redo": ed.tab().and_then(|t| t.history.redo_label()),
        })
    }

    fn screenshot(&mut self, ctx: &Context, p: &Value) -> Result<(), String> {
        let path = shot_path(p, &self.paths.root).ok_or("“path” must be a string")?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        within_roots(&path, &self.control_roots)?;
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
        ctx.request_repaint();
        Ok(())
    }
}

/// `params.path`, or the default screenshot file. `None` when it is not a string.
fn shot_path(p: &Value, data: &std::path::Path) -> Option<PathBuf> {
    match p.get("path").filter(|v| !v.is_null()) {
        None => Some(data.join("automation").join("screenshot.png")),
        Some(v) => v.as_str().map(PathBuf::from),
    }
}

fn save_png(img: &egui::ColorImage, path: &std::path::Path) -> Result<(), String> {
    let [w, h] = img.size;
    let mut bytes = Vec::with_capacity(w * h * 4);
    for c in &img.pixels {
        bytes.extend_from_slice(&c.to_srgba_unmultiplied());
    }
    let rgba = image::RgbaImage::from_raw(w as u32, h as u32, bytes)
        .ok_or("the screenshot has the wrong size")?;
    rgba.save(path).map_err(|e| e.to_string())
}

fn coord(p: &Value, key: &str) -> Result<f32, String> {
    p.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (-100_000.0..=100_000.0).contains(v))
        .map(|v| v as f32)
        .ok_or_else(|| format!("“{key}” must be a number (window points)"))
}

fn flag(p: &Value, key: &str) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// The frames of synthetic input for one request.
fn input_events(method: &str, p: &Value) -> Result<Vec<Vec<Event>>, String> {
    match method {
        "ui.move" => {
            let pos = Pos2::new(coord(p, "x")?, coord(p, "y")?);
            Ok(vec![vec![Event::PointerMoved(pos)]])
        }
        "ui.click" => {
            let pos = Pos2::new(coord(p, "x")?, coord(p, "y")?);
            let button = match p.get("button").and_then(Value::as_str).unwrap_or("primary") {
                "primary" => PointerButton::Primary,
                "secondary" => PointerButton::Secondary,
                "middle" => PointerButton::Middle,
                other => return Err(format!("unknown button “{other}”")),
            };
            let count = p.get("count").and_then(Value::as_u64).unwrap_or(1);
            if !(1..=MAX_CLICKS).contains(&count) {
                return Err(format!("“count” must be 1 to {MAX_CLICKS}"));
            }
            let press = |pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let mut frames = vec![vec![Event::PointerMoved(pos)]];
            for _ in 0..count {
                frames.push(vec![press(true)]);
                frames.push(vec![press(false)]);
            }
            Ok(frames)
        }
        "ui.key" => {
            let name = p
                .get("key")
                .and_then(Value::as_str)
                .ok_or("missing “key”")?;
            let key = Key::from_name(name).ok_or_else(|| format!("unknown key “{name}”"))?;
            let mut modifiers = Modifiers::NONE;
            if flag(p, "ctrl") {
                modifiers |= Modifiers::COMMAND;
            }
            if flag(p, "shift") {
                modifiers |= Modifiers::SHIFT;
            }
            if flag(p, "alt") {
                modifiers |= Modifiers::ALT;
            }
            let ev = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            // The window turns these chords into clipboard events.
            let clip = match (modifiers.command && !modifiers.shift, key) {
                (true, Key::C) => Some(Event::Copy),
                (true, Key::X) => Some(Event::Cut),
                (true, Key::V) => Some(Event::Paste(String::new())),
                _ => None,
            };
            let mut down = vec![ev(true)];
            down.extend(clip);
            Ok(vec![down, vec![ev(false)]])
        }
        "ui.type" => {
            let text = p
                .get("text")
                .and_then(Value::as_str)
                .ok_or("missing “text”")?;
            if text.chars().count() > MAX_TYPED {
                return Err(format!("“text” is longer than {MAX_TYPED} characters"));
            }
            Ok(vec![vec![Event::Text(text.to_owned())]])
        }
        _ => Err(format!("unknown method “{method}”")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_checked() {
        for (m, p) in [
            ("ui.click", json!({ "x": 1 })),
            ("ui.click", json!({ "x": 1, "y": 2, "count": 9 })),
            ("ui.click", json!({ "x": 1, "y": 2, "button": "fourth" })),
            ("ui.click", json!({ "x": 1e9, "y": 2 })),
            ("ui.key", json!({ "key": "NoSuchKey" })),
            ("ui.type", json!({ "text": 5 })),
        ] {
            assert!(input_events(m, &p).is_err(), "{m} {p}");
        }
        let click = input_events("ui.click", &json!({ "x": 10, "y": 20, "count": 2 })).unwrap();
        assert_eq!(click.len(), 5);
        let copy = input_events("ui.key", &json!({ "key": "C", "ctrl": true })).unwrap();
        assert!(copy[0].contains(&Event::Copy));
    }
}
