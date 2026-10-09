//! Capture: the Capture Window, the All-in-One selection overlay and the
//! hide → grab → select → deliver flow.

use crate::icons::{self, Icon};
use crate::settings::{CaptureMode, CaptureOptions, Preset, Settings, ShareTarget};
use crate::theme::Palette;
use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2,
};
use image::RgbaImage;
use snapcraft_capture::{DesktopShot, PxRect};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Window title prefix; our own windows are excluded from window detection.
pub const TITLE_PREFIX: &str = "SnapCraft";

/// A finished capture.
pub struct Captured {
    pub image: RgbaImage,
    pub source: Option<String>,
    pub options: CaptureOptions,
}

enum State {
    Idle,
    /// Our windows are hiding; grab when the delay has passed.
    Waiting { until: Instant, started: Instant, rx: Option<Receiver<Result<DesktopShot, String>>> },
    Selecting(Box<Overlay>),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureTab {
    #[default]
    AllInOne,
    Image,
}

/// Root-window geometry saved while it doubles as the selection overlay.
#[derive(Clone, Copy)]
struct SavedWindow {
    outer: Option<egui::Rect>,
    inner: Option<egui::Rect>,
    maximized: bool,
}

pub struct CaptureController {
    state: State,
    options: CaptureOptions,
    pub window_open: bool,
    tab: CaptureTab,
    /// The Capture Window was open when the capture started.
    reopen_window: bool,
    saved: Option<SavedWindow>,
    pub error: Option<String>,
}

impl Default for CaptureController {
    fn default() -> Self {
        Self {
            state: State::Idle,
            options: CaptureOptions::default(),
            window_open: false,
            tab: CaptureTab::default(),
            reopen_window: false,
            saved: None,
            error: None,
        }
    }
}

impl CaptureController {
    pub fn is_busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// True while the root window is showing the selection overlay.
    pub fn overlay_active(&self) -> bool {
        matches!(self.state, State::Selecting(_))
    }

    /// Begin a capture: hide our windows, wait for the delay, grab the screen.
    pub fn start(&mut self, ctx: &Context, options: CaptureOptions) {
        if self.is_busy() {
            return;
        }
        self.options = options;
        self.reopen_window = self.window_open;
        self.window_open = false;
        self.saved = Some(ctx.input(|i| {
            let v = i.viewport();
            SavedWindow { outer: v.outer_rect, inner: v.inner_rect, maximized: v.maximized.unwrap_or(false) }
        }));
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        let delay = Duration::from_secs(options.delay_secs as u64) + Duration::from_millis(350);
        self.state = State::Waiting { until: Instant::now() + delay, started: Instant::now(), rx: None };
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    /// Put the root window back the way it was before the capture.
    fn finish(&mut self, ctx: &Context) {
        let was_overlay = self.overlay_active();
        self.state = State::Idle;
        self.window_open = self.reopen_window && !self.options.preview_in_editor;
        if was_overlay {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(ViewportCommand::Decorations(true));
            if let Some(s) = self.saved {
                if let Some(o) = s.outer {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(o.min));
                }
                if let Some(i) = s.inner {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(i.size()));
                }
                if s.maximized {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                }
            }
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.request_repaint();
    }

    /// Turn the (hidden) root window into a borderless overlay over the desktop.
    fn become_overlay(&mut self, ctx: &Context, shot: &DesktopShot) {
        let b = shot.bounds;
        let scale = shot.primary_monitor().map_or(1.0, |m| m.scale).max(0.5);
        if self.saved.is_some_and(|s| s.maximized) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(b.x as f32 / scale, b.y as f32 / scale)));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(b.width as f32 / scale, b.height as f32 / scale)));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Drive the hide → grab part of the flow. Runs even while the window is
    /// hidden (called from `eframe::App::logic`).
    pub fn logic(&mut self, ctx: &Context) -> Option<Captured> {
        let State::Waiting { until, started, rx } = &mut self.state else { return None };
        if rx.is_none() && Instant::now() >= *until {
            let (tx, r) = channel();
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let shot = snapcraft_capture::capture_desktop(Some(TITLE_PREFIX)).map_err(|e| e.to_string());
                let _ = tx.send(shot);
                ctx2.request_repaint();
            });
            *rx = Some(r);
        }
        let mut next = rx.as_ref().and_then(|r| r.try_recv().ok());
        if started.elapsed() > Duration::from_secs(30 + self.options.delay_secs as u64) {
            next = Some(Err("capture timed out".into()));
        }
        match next {
            Some(Ok(shot)) => {
                if self.options.mode == CaptureMode::Fullscreen {
                    let img = shot.active_monitor().and_then(|m| shot.crop(m.rect));
                    let source = shot.active_monitor().map(|m| m.name.clone());
                    self.finish(ctx);
                    let options = self.options;
                    return img.map(|image| Captured { image, source, options });
                }
                self.become_overlay(ctx, &shot);
                let ov = Overlay::new(ctx, shot, self.options.mode, self.options.magnifier);
                self.state = State::Selecting(Box::new(ov));
            }
            Some(Err(e)) => {
                self.error = Some(e);
                self.finish(ctx);
            }
            None => ctx.request_repaint_after(Duration::from_millis(30)),
        }
        None
    }

    /// Draw the selection overlay into the root window.
    pub fn overlay_ui(&mut self, ui: &mut egui::Ui) -> Option<Captured> {
        let State::Selecting(ov) = &mut self.state else { return None };
        let mut outcome = None;
        egui::CentralPanel::no_frame().show(ui, |ui| outcome = ov.ui(ui));
        match outcome? {
            OverlayOutcome::Done { rect, source, copy_only } => {
                let img = ov.shot.crop(rect);
                let mut options = self.options;
                if copy_only {
                    options.copy_to_clipboard = true;
                    options.preview_in_editor = false;
                }
                self.finish(ui.ctx());
                img.map(|image| Captured { image, source, options })
            }
            OverlayOutcome::Cancel => {
                self.finish(ui.ctx());
                None
            }
        }
    }

    // ------------------------------------------------------------ window

    pub fn capture_window(&mut self, ctx: &Context, settings: &mut Settings) {
        if !self.window_open {
            return;
        }
        let builder = ViewportBuilder::default()
            .with_title(format!("{TITLE_PREFIX} Capture"))
            .with_inner_size([640.0, 380.0])
            .with_min_inner_size([560.0, 340.0])
            .with_resizable(true);
        let mut start: Option<CaptureOptions> = None;
        let mut close = false;
        ctx.show_viewport_immediate(ViewportId::from_hash_of("snapcraft-capture-window"), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            if ctx.input(|i| i.viewport().close_requested()) {
                close = true;
            }
            let pal = Palette::get(&ctx);
            egui::Panel::top("cw-tabs").frame(egui::Frame::new().fill(pal.toolbar).inner_margin(8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (t, label, icon) in [
                        (CaptureTab::AllInOne, "All-in-One", Icon::AllInOne),
                        (CaptureTab::Image, "Image", Icon::Image),
                    ] {
                        let sel = self.tab == t;
                        if crate::editor::toolbar::big_button(ui, icon, label, sel, true, true).clicked() {
                            self.tab = t;
                        }
                    }
                });
            });
            egui::Panel::left("cw-presets").resizable(false).exact_size(190.0).show(ui, |ui| {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Presets").strong());
                ui.separator();
                let mut run = None;
                for (i, p) in settings.presets.iter().enumerate() {
                    let r = ui.add(egui::Button::new(format!("{}\n{}", p.name, p.mode.name())).min_size(vec2(170.0, 34.0)));
                    if r.on_hover_text("Click to capture with this preset").clicked() {
                        run = Some(i);
                    }
                }
                if ui.button("+ Save current as preset").clicked() {
                    let o = &settings.capture;
                    settings.presets.push(Preset {
                        name: format!("{} preset", o.mode.name()),
                        mode: o.mode,
                        delay_secs: o.delay_secs,
                        share: o.share,
                        preview_in_editor: o.preview_in_editor,
                        copy_to_clipboard: o.copy_to_clipboard,
                    });
                }
                if let Some(i) = run {
                    let p = settings.presets[i].clone();
                    start = Some(CaptureOptions {
                        mode: p.mode,
                        delay_secs: p.delay_secs,
                        share: p.share,
                        preview_in_editor: p.preview_in_editor,
                        copy_to_clipboard: p.copy_to_clipboard,
                        ..settings.capture
                    });
                }
            });
            egui::CentralPanel::default().show(ui, |ui| {
                let o = &mut settings.capture;
                if self.tab == CaptureTab::AllInOne {
                    o.mode = CaptureMode::AllInOne;
                }
                egui::Grid::new("cw-grid").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                    ui.label("Selection");
                    egui::ComboBox::from_id_salt("cw-sel").selected_text(o.mode.name()).show_ui(ui, |ui| {
                        for m in [CaptureMode::AllInOne, CaptureMode::Region, CaptureMode::Window, CaptureMode::Fullscreen] {
                            ui.selectable_value(&mut o.mode, m, m.name());
                        }
                    });
                    ui.end_row();
                    ui.label("Share");
                    egui::ComboBox::from_id_salt("cw-share").selected_text(o.share.name()).show_ui(ui, |ui| {
                        for s in [ShareTarget::None, ShareTarget::Clipboard, ShareTarget::File] {
                            ui.selectable_value(&mut o.share, s, s.name());
                        }
                    });
                    ui.end_row();
                    ui.label("Time delay");
                    ui.add(egui::DragValue::new(&mut o.delay_secs).range(0..=60).suffix(" s"));
                    ui.end_row();
                    ui.label("Options");
                    ui.vertical(|ui| {
                        ui.checkbox(&mut o.preview_in_editor, "Preview in Editor");
                        ui.checkbox(&mut o.copy_to_clipboard, "Copy to clipboard");
                        ui.checkbox(&mut o.magnifier, "Show magnifier");
                        ui.add_enabled(false, egui::Checkbox::new(&mut o.capture_cursor, "Capture cursor (coming soon)"));
                    });
                    ui.end_row();
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::BOTTOM), |ui| {
                    let (rect, resp) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::click());
                    let c = if resp.hovered() { pal.capture_red.gamma_multiply(0.85) } else { pal.capture_red };
                    ui.painter().circle_filled(rect.center(), 38.0, c);
                    ui.painter().circle_filled(rect.center(), 14.0, Color32::WHITE);
                    if resp.on_hover_text(format!("Capture ({})", settings.capture_hotkey)).clicked() {
                        start = Some(settings.capture);
                    }
                    ui.label(egui::RichText::new(format!("Hotkey: {}", settings.capture_hotkey)).small().color(pal.text_dim));
                });
            });
        });
        if close {
            self.window_open = false;
        }
        if let Some(o) = start {
            self.start(ctx, o);
        }
    }
}

// -------------------------------------------------------------------- overlay

enum OverlayOutcome {
    Done { rect: PxRect, source: Option<String>, copy_only: bool },
    Cancel,
}

struct Overlay {
    shot: DesktopShot,
    tex: TextureHandle,
    mode: CaptureMode,
    magnifier: bool,
    drag_start: Option<(i32, i32)>,
    selection: Option<(PxRect, Option<String>)>,
    focused: bool,
}

impl Overlay {
    fn new(ctx: &Context, shot: DesktopShot, mode: CaptureMode, magnifier: bool) -> Self {
        let ci = egui::ColorImage::from_rgba_unmultiplied(
            [shot.image.width() as usize, shot.image.height() as usize],
            shot.image.as_raw(),
        );
        let tex = ctx.load_texture("capture-overlay", ci, TextureOptions::NEAREST);
        Self { shot, tex, mode, magnifier, drag_start: None, selection: None, focused: false }
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> Option<OverlayOutcome> {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let resp = ui.interact(full, ui.id().with("overlay"), Sense::click_and_drag());
        let painter = ui.painter();
        let b = self.shot.bounds;
        let sx = full.width() / b.width as f32;
        let sy = full.height() / b.height as f32;
        let to_px = |p: Pos2| ((b.x as f32 + (p.x - full.min.x) / sx).round() as i32, (b.y as f32 + (p.y - full.min.y) / sy).round() as i32);
        let to_pt = |x: i32, y: i32| pos2(full.min.x + (x - b.x) as f32 * sx, full.min.y + (y - b.y) as f32 * sy);
        let px_rect_to_pt = |r: PxRect| Rect::from_min_max(to_pt(r.x, r.y), to_pt(r.x + r.width as i32, r.y + r.height as i32));

        painter.image(self.tex.id(), full, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return Some(OverlayOutcome::Cancel);
        }
        let hover = ctx.pointer_hover_pos();
        let hover_px = hover.map(to_px);

        // Selection in progress or done.
        let mut current: Option<(PxRect, Option<String>)> = self.selection.clone();
        if self.selection.is_none() {
            if let (Some(start), Some(h)) = (self.drag_start, hover_px) {
                let (x0, y0) = (start.0.min(h.0), start.1.min(h.1));
                let (x1, y1) = (start.0.max(h.0), start.1.max(h.1));
                current = Some((PxRect { x: x0, y: y0, width: (x1 - x0).max(1) as u32, height: (y1 - y0).max(1) as u32 }, None));
            } else if let Some((x, y)) = hover_px {
                // Auto-detect the window (or monitor) under the cursor.
                current = match self.shot.window_at(x, y) {
                    Some(w) => w.rect.intersect(&b).map(|r| (r, Some(w.title.clone()))),
                    None => self.shot.monitor_at(x, y).map(|m| (m.rect, Some(m.name.clone()))),
                };
            }
        }

        // Dim everything except the selection.
        let dim = Color32::from_black_alpha(110);
        match &current {
            Some((r, _)) => {
                let sr = px_rect_to_pt(*r);
                for band in [
                    Rect::from_min_max(full.min, pos2(full.max.x, sr.min.y)),
                    Rect::from_min_max(pos2(full.min.x, sr.max.y), full.max),
                    Rect::from_min_max(pos2(full.min.x, sr.min.y), pos2(sr.min.x, sr.max.y)),
                    Rect::from_min_max(pos2(sr.max.x, sr.min.y), pos2(full.max.x, sr.max.y)),
                ] {
                    if band.is_positive() {
                        painter.rect_filled(band, 0, dim);
                    }
                }
                let col = Color32::from_rgb(255, 160, 0);
                painter.rect_stroke(sr, 0, Stroke::new(2.0, col), StrokeKind::Outside);
                let label = format!("{} × {}", r.width, r.height);
                let g = painter.layout_no_wrap(label, FontId::proportional(13.0), Color32::WHITE);
                let lr = Rect::from_min_size(sr.left_top() - vec2(0.0, g.size().y + 8.0), g.size() + vec2(10.0, 6.0));
                let lr = if lr.min.y < full.min.y { lr.translate(vec2(0.0, g.size().y + 12.0)) } else { lr };
                painter.rect_filled(lr, 4, Color32::from_black_alpha(200));
                painter.galley(lr.min + vec2(5.0, 3.0), g, Color32::WHITE);
            }
            None => {
                painter.rect_filled(full, 0, dim);
            }
        }

        // Crosshair + magnifier while choosing.
        if self.selection.is_none() {
            if let (Some(h), Some((px, py))) = (hover, hover_px) {
                let cross = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 160, 0, 200));
                painter.line_segment([pos2(full.min.x, h.y), pos2(full.max.x, h.y)], cross);
                painter.line_segment([pos2(h.x, full.min.y), pos2(h.x, full.max.y)], cross);
                if self.magnifier {
                    self.loupe(painter, full, h, (px, py));
                }
                ctx.set_cursor_icon(CursorIcon::Crosshair);
            }
        }

        // Pointer handling.
        if self.selection.is_none() {
            if resp.drag_started() {
                if let Some(pp) = ctx.input(|i| i.pointer.press_origin()) {
                    self.drag_start = Some(to_px(pp));
                }
            }
            if resp.drag_stopped() {
                if let Some(sel) = current.clone().filter(|(r, _)| r.width > 3 && r.height > 3) {
                    self.drag_start = None;
                    return self.accept(sel);
                }
                self.drag_start = None;
            } else if resp.clicked() {
                if let Some(sel) = current.clone() {
                    return self.accept(sel);
                }
            }
        } else if let Some((r, src)) = self.selection.clone() {
            // All-in-One toolbar.
            let sr = px_rect_to_pt(r);
            let tb_size = vec2(300.0, 44.0);
            let mut pos = pos2(sr.center().x - tb_size.x / 2.0, sr.max.y + 10.0);
            if pos.y + tb_size.y > full.max.y {
                pos.y = sr.max.y - tb_size.y - 10.0;
            }
            pos.x = pos.x.clamp(full.min.x + 4.0, full.max.x - tb_size.x - 4.0);
            let tb = Rect::from_min_size(pos, tb_size);
            let mut outcome = None;
            ui.scope_builder(egui::UiBuilder::new().max_rect(tb), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgb(40, 42, 46))
                    .corner_radius(8)
                    .inner_margin(6)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let white = |t: &str| egui::RichText::new(t).color(Color32::WHITE);
                            if ui.add(egui::Button::new(white("📷 Capture Image")).fill(Color32::from_rgb(226, 54, 45))).clicked() {
                                outcome = Some(OverlayOutcome::Done { rect: r, source: src.clone(), copy_only: false });
                            }
                            if ui.add(egui::Button::new(white("Copy")).fill(Color32::from_rgb(70, 72, 78))).clicked() {
                                outcome = Some(OverlayOutcome::Done { rect: r, source: src.clone(), copy_only: true });
                            }
                            if ui.add(egui::Button::new(white("Redo")).fill(Color32::from_rgb(70, 72, 78))).clicked() {
                                self.selection = None;
                            }
                            if ui.add(egui::Button::new(white("✕")).fill(Color32::from_rgb(70, 72, 78))).clicked() {
                                outcome = Some(OverlayOutcome::Cancel);
                            }
                        });
                    });
            });
            if outcome.is_some() {
                return outcome;
            }
            if ctx.input(|i| i.key_pressed(Key::Enter)) {
                return Some(OverlayOutcome::Done { rect: r, source: src, copy_only: false });
            }
        }
        let _ = icons::Icon::Capture;
        let _ = Align2::CENTER_CENTER;
        None
    }

    fn accept(&mut self, sel: (PxRect, Option<String>)) -> Option<OverlayOutcome> {
        match self.mode {
            CaptureMode::AllInOne => {
                self.selection = Some(sel);
                None
            }
            _ => Some(OverlayOutcome::Done { rect: sel.0, source: sel.1, copy_only: false }),
        }
    }

    fn loupe(&self, painter: &egui::Painter, full: Rect, at: Pos2, (px, py): (i32, i32)) {
        let b = self.shot.bounds;
        let n = 15.0; // pixels across
        let size = 128.0;
        let mut pos = at + vec2(24.0, 24.0);
        if pos.x + size > full.max.x {
            pos.x = at.x - 24.0 - size;
        }
        if pos.y + size + 22.0 > full.max.y {
            pos.y = at.y - 24.0 - size - 22.0;
        }
        let r = Rect::from_min_size(pos, vec2(size, size));
        let (w, h) = (b.width as f32, b.height as f32);
        let u0 = ((px - b.x) as f32 - n / 2.0) / w;
        let v0 = ((py - b.y) as f32 - n / 2.0) / h;
        let uv = Rect::from_min_max(pos2(u0, v0), pos2(u0 + n / w, v0 + n / h));
        painter.rect_filled(r, 0, Color32::BLACK);
        painter.image(self.tex.id(), r, uv, Color32::WHITE);
        let cell = size / n;
        let c = r.center();
        painter.rect_stroke(Rect::from_center_size(c, vec2(cell, cell)), 0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Middle);
        painter.rect_stroke(r, 0, Stroke::new(2.0, Color32::from_rgb(255, 160, 0)), StrokeKind::Outside);
        let info = Rect::from_min_size(r.left_bottom() + vec2(0.0, 2.0), vec2(size, 20.0));
        painter.rect_filled(info, 0, Color32::from_black_alpha(200));
        painter.text(info.center(), Align2::CENTER_CENTER, format!("{px}, {py}"), FontId::monospace(12.0), Color32::WHITE);
    }
}
