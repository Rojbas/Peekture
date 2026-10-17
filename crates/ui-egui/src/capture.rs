//! Capture: the Capture Window, the All-in-One selection overlay and the
//! (countdown →) hide → grab → select → deliver flow, including Scrolling and
//! Panoramic capture.
//!
//! While a capture runs the root window is borrowed: it becomes the delay
//! countdown widget, the full-desktop selection overlay or the Panoramic
//! control panel, and is restored afterwards. The app calls
//! [`CaptureController::overlay_ui`] instead of its normal UI whenever
//! [`CaptureController::overlay_active`] is true.

use crate::capture_stitch::{self, Job, PanelAction};
use crate::editor::toolbar;
use crate::icons::Icon;
use crate::settings::{CaptureMode, CaptureOptions, Preset, Settings, ShareTarget};
use crate::theme::Palette;
use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2,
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
    /// Time-delay countdown; the root window is a small countdown widget.
    Countdown {
        until: Instant,
    },
    /// Our windows are hiding; grab when the delay has passed.
    Waiting {
        until: Instant,
        started: Instant,
        rx: Option<Receiver<Result<DesktopShot, String>>>,
    },
    Selecting(Box<Overlay>),
    /// Automatic scrolling capture; the root window is hidden.
    Scrolling {
        job: Job,
        source: Option<String>,
    },
    /// Manual panoramic capture; the root window is the control panel.
    /// `job` is `None` until Start is pressed.
    Panoramic {
        rect: PxRect,
        source: Option<String>,
        job: Option<Job>,
        stopping: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureTab {
    #[default]
    AllInOne,
    Image,
}

/// Root-window geometry saved while it is borrowed by the capture flow.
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
    /// The root window was made borderless / moved / resized.
    reshaped: bool,
    /// Our windows are currently excluded from screen capture.
    excluded: bool,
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
            reshaped: false,
            excluded: false,
            error: None,
        }
    }
}

/// Countdown widget size (points).
const COUNTDOWN_SIZE: Vec2 = vec2(200.0, 84.0);
/// Panoramic control panel size (points).
const PANEL_SIZE: Vec2 = vec2(280.0, 104.0);

impl CaptureController {
    pub fn is_busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// True while the root window belongs to the capture flow (countdown,
    /// selection overlay, scrolling, panoramic panel): the app must call
    /// [`overlay_ui`](Self::overlay_ui) instead of drawing its own UI.
    pub fn overlay_active(&self) -> bool {
        matches!(
            self.state,
            State::Countdown { .. }
                | State::Selecting(_)
                | State::Scrolling { .. }
                | State::Panoramic { .. }
        )
    }

    /// Begin a capture: count down (if there is a delay), hide our windows,
    /// grab the screen.
    pub fn start(&mut self, ctx: &Context, options: CaptureOptions) {
        if self.is_busy() {
            return;
        }
        self.options = options;
        self.reopen_window = self.window_open;
        self.window_open = false;
        self.saved = Some(ctx.input(|i| {
            let v = i.viewport();
            SavedWindow {
                outer: v.outer_rect,
                inner: v.inner_rect,
                maximized: v.maximized.unwrap_or(false),
            }
        }));
        if options.delay_secs > 0 {
            self.become_countdown(ctx);
            self.state = State::Countdown {
                until: Instant::now() + Duration::from_secs(options.delay_secs as u64),
            };
        } else {
            self.hide_and_wait(ctx);
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    fn hide_and_wait(&mut self, ctx: &Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        let now = Instant::now();
        self.state = State::Waiting {
            until: now + Duration::from_millis(350),
            started: now,
            rx: None,
        };
    }

    /// Put the root window back the way it was before the capture.
    fn finish(&mut self, ctx: &Context) {
        self.state = State::Idle;
        self.window_open = self.reopen_window && !self.options.preview_in_editor;
        if self.excluded {
            snapcraft_capture::exclude_own_windows_from_capture(false);
            self.excluded = false;
        }
        if std::mem::take(&mut self.reshaped) {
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

    /// Turn the root window into a borderless, always-on-top window at
    /// `pos` (virtual-desktop pixels) with `size` (points).
    fn reshape(&mut self, ctx: &Context, pos: (i32, i32), size: Vec2, scale: f32) {
        if self.saved.is_some_and(|s| s.maximized) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(
            pos.0 as f32 / scale,
            pos.1 as f32 / scale,
        )));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.reshaped = true;
    }

    /// Turn the (hidden) root window into a borderless overlay over the desktop.
    fn become_overlay(&mut self, ctx: &Context, shot: &DesktopShot) {
        let b = shot.bounds;
        let scale = shot.primary_monitor().map_or(1.0, |m| m.scale).max(0.5);
        self.reshape(
            ctx,
            (b.x, b.y),
            vec2(b.width as f32 / scale, b.height as f32 / scale),
            scale,
        );
    }

    /// Show the countdown widget in the bottom-right corner of the primary monitor.
    fn become_countdown(&mut self, ctx: &Context) {
        let monitors = snapcraft_capture::monitors().unwrap_or_default();
        let m = monitors.iter().find(|m| m.primary).or(monitors.first());
        let (rect, scale) = m.map_or(
            (
                PxRect {
                    x: 0,
                    y: 0,
                    width: 1280,
                    height: 720,
                },
                1.0,
            ),
            |m| (m.rect, m.scale.max(0.5)),
        );
        let (w, h) = (
            (COUNTDOWN_SIZE.x * scale) as i32,
            (COUNTDOWN_SIZE.y * scale) as i32,
        );
        let margin = (24.0 * scale) as i32;
        let pos = (
            rect.x + rect.width as i32 - w - margin,
            rect.y + rect.height as i32 - h - margin * 3,
        );
        self.reshape(ctx, pos, COUNTDOWN_SIZE, scale);
    }

    /// Turn the overlay into the Panoramic control panel, next to `region`.
    fn become_panel(&mut self, ctx: &Context, shot: &DesktopShot, region: PxRect) {
        let scale = shot.primary_monitor().map_or(1.0, |m| m.scale).max(0.5);
        let (cx, cy) = (
            region.x + region.width as i32 / 2,
            region.y + region.height as i32 / 2,
        );
        let monitor = shot
            .monitor_at(cx, cy)
            .or(shot.primary_monitor())
            .map_or(shot.bounds, |m| m.rect);
        let size_px = ((PANEL_SIZE.x * scale) as u32, (PANEL_SIZE.y * scale) as u32);
        let pos = capture_stitch::panel_position(region, monitor, size_px);
        self.reshape(ctx, pos, PANEL_SIZE, scale);
    }

    /// Drive the parts of the flow that run while the window is hidden or
    /// waiting on a worker (called from `eframe::App::logic`).
    pub fn logic(&mut self, ctx: &Context) -> Option<Captured> {
        match &mut self.state {
            State::Countdown { until } => {
                if Instant::now() >= *until {
                    self.hide_and_wait(ctx);
                }
                ctx.request_repaint_after(Duration::from_millis(100));
                None
            }
            State::Waiting { .. } => self.logic_grab(ctx),
            State::Scrolling { job, source } => {
                let result = job.poll();
                let source = source.clone();
                match result {
                    None => {
                        ctx.request_repaint_after(Duration::from_millis(100));
                        None
                    }
                    Some(r) => self.deliver(ctx, r, source),
                }
            }
            State::Panoramic {
                job: Some(job),
                source,
                ..
            } => {
                let result = job.poll();
                let source = source.clone();
                result.and_then(|r| self.deliver(ctx, r, source))
            }
            _ => None,
        }
    }

    /// Hand a Scrolling / Panoramic result back through the `Captured` path.
    fn deliver(
        &mut self,
        ctx: &Context,
        r: capture_stitch::JobResult,
        source: Option<String>,
    ) -> Option<Captured> {
        self.finish(ctx);
        match r {
            Ok(Some(image)) => Some(Captured {
                image,
                source,
                options: self.options,
            }),
            Ok(None) => None,
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    fn logic_grab(&mut self, ctx: &Context) -> Option<Captured> {
        let State::Waiting { until, started, rx } = &mut self.state else {
            return None;
        };
        if rx.is_none() && Instant::now() >= *until {
            let (tx, r) = channel();
            let ctx2 = ctx.clone();
            std::thread::spawn(move || {
                let shot = snapcraft_capture::capture_desktop(Some(TITLE_PREFIX))
                    .map_err(|e| e.to_string());
                let _ = tx.send(shot);
                ctx2.request_repaint();
            });
            *rx = Some(r);
        }
        let mut next = rx.as_ref().and_then(|r| r.try_recv().ok());
        if started.elapsed() > Duration::from_secs(30) {
            next = Some(Err("capture timed out".into()));
        }
        match next {
            Some(Ok(shot)) => {
                if self.options.mode == CaptureMode::Fullscreen {
                    let img = shot.active_monitor().and_then(|m| shot.crop(m.rect));
                    let source = shot.active_monitor().map(|m| m.name.clone());
                    self.finish(ctx);
                    let options = self.options;
                    return img.map(|image| Captured {
                        image,
                        source,
                        options,
                    });
                }
                self.become_overlay(ctx, &shot);
                // Only the modes that ask for a window offer the one under the cursor.
                let pick_windows = matches!(
                    self.options.mode,
                    CaptureMode::Window | CaptureMode::Scrolling
                );
                let ov = Overlay::new(ctx, shot, self.options.magnifier, pick_windows);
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

    /// Draw whatever the root window currently is during a capture: the
    /// countdown, the selection overlay or the Panoramic control panel.
    pub fn overlay_ui(&mut self, ui: &mut egui::Ui) -> Option<Captured> {
        let ctx = ui.ctx().clone();
        match &mut self.state {
            State::Countdown { until } => {
                let left = until.saturating_duration_since(Instant::now());
                if countdown_ui(ui, left.as_secs_f32().ceil() as u32) {
                    self.finish(&ctx);
                }
                None
            }
            State::Selecting(ov) => {
                let mut outcome = None;
                egui::CentralPanel::no_frame().show(ui, |ui| outcome = ov.ui(ui));
                match outcome? {
                    OverlayOutcome::Done { rect, source } => self.selected(&ctx, rect, source),
                    OverlayOutcome::Cancel => {
                        self.finish(&ctx);
                        None
                    }
                }
            }
            State::Panoramic {
                rect,
                job,
                stopping,
                ..
            } => {
                match capture_stitch::panoramic_panel(ui, job.as_ref(), *stopping)? {
                    PanelAction::Start => {
                        if !self.excluded {
                            // Keep the panel out of its own frames.
                            snapcraft_capture::exclude_own_windows_from_capture(true);
                            self.excluded = true;
                        }
                        *job = Some(capture_stitch::start_panoramic(&ctx, *rect));
                    }
                    PanelAction::Stop => {
                        if let Some(j) = job {
                            j.stop();
                            *stopping = true;
                        }
                    }
                    PanelAction::Cancel => {
                        if let Some(j) = job {
                            j.cancel();
                        }
                        self.finish(&ctx);
                    }
                }
                None
            }
            State::Scrolling { .. } => {
                // The window is hidden; nothing to draw.
                egui::CentralPanel::no_frame().show(ui, |_| {});
                None
            }
            _ => None,
        }
    }

    /// A region / window was picked in the overlay.
    fn selected(
        &mut self,
        ctx: &Context,
        rect: PxRect,
        source: Option<String>,
    ) -> Option<Captured> {
        let State::Selecting(ov) = &self.state else {
            return None;
        };
        match self.options.mode {
            CaptureMode::Scrolling => {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                let job = capture_stitch::start_scrolling(ctx, rect);
                self.state = State::Scrolling { job, source };
                None
            }
            CaptureMode::Panoramic => {
                let Some(rect) = rect.intersect(&ov.shot.bounds) else {
                    self.finish(ctx);
                    return None;
                };
                let shot = match std::mem::replace(&mut self.state, State::Idle) {
                    State::Selecting(ov) => ov.shot,
                    _ => return None,
                };
                self.become_panel(ctx, &shot, rect);
                self.state = State::Panoramic {
                    rect,
                    source,
                    job: None,
                    stopping: false,
                };
                None
            }
            _ => {
                let img = ov.shot.crop(rect);
                self.finish(ctx);
                let options = self.options;
                img.map(|image| Captured {
                    image,
                    source,
                    options,
                })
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
            .with_inner_size([700.0, 420.0])
            .with_min_inner_size([640.0, 380.0])
            .with_resizable(true);
        let mut start: Option<CaptureOptions> = None;
        let mut close = false;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("snapcraft-capture-window"),
            builder,
            |ui, _| {
                let ctx = ui.ctx().clone();
                if ctx.input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                let pal = Palette::get(&ctx);
                // Left: what to capture.
                egui::Panel::left("cw-tabs")
                    .resizable(false)
                    .exact_size(76.0)
                    .frame(egui::Frame::new().fill(pal.toolbar).inner_margin(6))
                    .show(ui, |ui| {
                        for (t, label, icon) in [
                            (CaptureTab::AllInOne, "All-in-One", Icon::AllInOne),
                            (CaptureTab::Image, "Image", Icon::Image),
                        ] {
                            let sel = self.tab == t;
                            if toolbar::big_button(ui, icon, label, sel, true, true).clicked() {
                                self.tab = t;
                            }
                        }
                    });
                // Bottom: presets.
                egui::Panel::bottom("cw-presets")
                    .resizable(false)
                    .exact_size(150.0)
                    .frame(
                        egui::Frame::new()
                            .fill(pal.panel)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .stroke(egui::Stroke::new(1.0, pal.border)),
                    )
                    .show(ui, |ui| {
                        if let Some(o) = presets_list(ui, settings) {
                            start = Some(o);
                        }
                    });
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(pal.panel).inner_margin(14))
                    .show(ui, |ui| {
                        if self.tab == CaptureTab::AllInOne {
                            settings.capture.mode = CaptureMode::AllInOne;
                        }
                        ui.horizontal_top(|ui| {
                            capture_choices(ui, &mut settings.capture, self.tab);
                            ui.add_space(18.0);
                            capture_switches(ui, &mut settings.capture);
                            ui.with_layout(
                                egui::Layout::top_down(egui::Align::Center),
                                |ui| {
                                    if capture_button(ui, &settings.capture_hotkey) {
                                        start = Some(settings.capture);
                                    }
                                    if ui
                                        .small_button("Reset")
                                        .on_hover_text("Restore the default capture settings")
                                        .clicked()
                                    {
                                        settings.capture = CaptureOptions::default();
                                    }
                                },
                            );
                        });
                        let hint = match settings.capture.mode {
                            CaptureMode::Scrolling => Some("Pick a window or region; it is scrolled to the end automatically. Move the mouse to stop early."),
                            CaptureMode::Panoramic => Some("Pick a region, press Start, then scroll or pan it yourself. Press Stop when done."),
                            _ => None,
                        };
                        if let Some(h) = hint {
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new(h).small().color(pal.text_dim));
                        }
                    });
            },
        );
        if close {
            self.window_open = false;
        }
        if let Some(o) = start {
            self.start(ctx, o);
        }
    }
}

/// Selection, Effects and Share drop-downs.
fn capture_choices(ui: &mut egui::Ui, o: &mut CaptureOptions, tab: CaptureTab) {
    let extras = crate::roadmap::CAPTURE_EXTRAS;
    egui::Grid::new("cw-grid")
        .num_columns(2)
        .spacing([10.0, 12.0])
        .show(ui, |ui| {
            ui.label("Selection:");
            ui.add_enabled_ui(tab == CaptureTab::Image, |ui| {
                egui::ComboBox::from_id_salt("cw-sel")
                    .width(150.0)
                    .selected_text(o.mode.name())
                    .show_ui(ui, |ui| {
                        for m in [
                            CaptureMode::AllInOne,
                            CaptureMode::Region,
                            CaptureMode::Window,
                            CaptureMode::Fullscreen,
                            CaptureMode::Scrolling,
                            CaptureMode::Panoramic,
                        ] {
                            ui.selectable_value(&mut o.mode, m, m.name());
                        }
                        ui.menu_button("Advanced", |ui| {
                            for name in ["Object", "Multiple Area", "Menu", "Freehand", "File"] {
                                extras.menu_item(ui, name, "");
                            }
                        });
                    });
            })
            .response
            .on_disabled_hover_text("All-in-One picks a region, window or screen as you go");
            ui.end_row();
            ui.label("Effects:");
            ui.add_enabled_ui(false, |ui| {
                egui::ComboBox::from_id_salt("cw-effects")
                    .width(150.0)
                    .selected_text(extras.label("None"))
                    .show_ui(ui, |_| {});
            })
            .response
            .on_disabled_hover_text(extras.hover());
            ui.end_row();
            ui.label("Share:");
            egui::ComboBox::from_id_salt("cw-share")
                .width(150.0)
                .selected_text(o.share.name())
                .show_ui(ui, |ui| {
                    for s in [ShareTarget::None, ShareTarget::Clipboard, ShareTarget::File] {
                        ui.selectable_value(&mut o.share, s, s.name());
                    }
                });
            ui.end_row();
        });
}

/// The on/off options, with the delay in seconds behind "›".
fn capture_switches(ui: &mut egui::Ui, o: &mut CaptureOptions) {
    let extras = crate::roadmap::CAPTURE_EXTRAS;
    egui::Grid::new("cw-switches")
        .num_columns(3)
        .spacing([12.0, 10.0])
        .show(ui, |ui| {
            ui.label("Preview in Editor");
            crate::theme::toggle_switch(ui, &mut o.preview_in_editor, true);
            ui.end_row();
            ui.label("Copy to Clipboard");
            crate::theme::toggle_switch(ui, &mut o.copy_to_clipboard, true);
            ui.end_row();
            ui.add_enabled(false, egui::Label::new(extras.label("Capture Cursor")))
                .on_disabled_hover_text(extras.hover());
            crate::theme::toggle_switch(ui, &mut o.capture_cursor, false);
            ui.end_row();
            ui.label("Show Magnifier");
            crate::theme::toggle_switch(ui, &mut o.magnifier, true);
            ui.end_row();
            let label = if o.delay_secs > 0 {
                format!("Time Delay ({} s)", o.delay_secs)
            } else {
                "Time Delay".to_owned()
            };
            ui.label(label);
            let mut on = o.delay_secs > 0;
            if crate::theme::toggle_switch(ui, &mut on, true).changed() {
                o.delay_secs = if on { 5 } else { 0 };
            }
            let more = ui.small_button("›").on_hover_text("Delay in seconds");
            egui::Popup::menu(&more).show(|ui| {
                ui.add(
                    egui::DragValue::new(&mut o.delay_secs)
                        .range(0..=60)
                        .suffix(" s"),
                );
            });
            ui.end_row();
        });
}

/// The big red round Capture button with its hotkey; true when clicked.
fn capture_button(ui: &mut egui::Ui, hotkey: &str) -> bool {
    let pal = Palette::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::click());
    let c = if resp.hovered() {
        pal.capture_red.gamma_multiply(0.85)
    } else {
        pal.capture_red
    };
    ui.painter().circle_filled(rect.center(), 40.0, c);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "Capture",
        FontId::proportional(15.0),
        Color32::WHITE,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Capture"));
    let shown = key_name(hotkey);
    let clicked = resp.on_hover_text(format!("Capture ({shown})")).clicked();
    ui.label(egui::RichText::new(shown).color(pal.text_dim));
    clicked
}

/// "PrintScreen" → "Print Screen": a key name as people write it.
fn key_name(key: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in key.chars() {
        if c.is_uppercase() && prev_lower {
            out.push(' ');
        }
        prev_lower = c.is_lowercase();
        out.push(c);
    }
    out
}

/// Presets: click one to capture with it; "+" saves the current settings.
fn presets_list(ui: &mut egui::Ui, settings: &mut Settings) -> Option<CaptureOptions> {
    let pal = Palette::get(ui.ctx());
    let extras = crate::roadmap::CAPTURE_EXTRAS;
    let mut run = None;
    let mut remove = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Presets").strong());
        if ui
            .small_button("+")
            .on_hover_text("Save the current settings as a preset")
            .clicked()
        {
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
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.link("Open Editor").clicked() {
                let root = ViewportId::ROOT;
                ui.ctx()
                    .send_viewport_cmd_to(root, ViewportCommand::Minimized(false));
                ui.ctx()
                    .send_viewport_cmd_to(root, ViewportCommand::Visible(true));
                ui.ctx().send_viewport_cmd_to(root, ViewportCommand::Focus);
            }
        });
    });
    ui.separator();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, p) in settings.presets.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    crate::icons::paint(ui.painter(), r, mode_icon(p.mode), pal.icon);
                    let name = ui
                        .add(egui::Button::new(&p.name).frame(false))
                        .on_hover_text(format!("Capture with this preset ({})", p.mode.name()));
                    if name.clicked() {
                        run = Some(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (gr, gear) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                        if gear.hovered() {
                            ui.painter().rect_filled(gr, 4, pal.hover);
                        }
                        crate::icons::paint(ui.painter(), gr.shrink(3.0), Icon::Gear, pal.icon);
                        gear.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                true,
                                "Preset options",
                            )
                        });
                        egui::Popup::menu(&gear.on_hover_text("Rename or delete this preset"))
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                            .show(|ui| {
                                ui.set_min_width(200.0);
                                ui.label("Name");
                                ui.text_edit_singleline(&mut p.name);
                                ui.separator();
                                if ui.button("Delete preset").clicked() {
                                    remove = Some(i);
                                    ui.close();
                                }
                            });
                        ui.add_enabled(false, egui::Label::new(extras.label("Add Hotkey")))
                            .on_disabled_hover_text(extras.hover());
                    });
                });
            }
        });
    if let Some(i) = remove {
        settings.presets.remove(i);
    }
    let p = settings.presets.get(run?)?.clone();
    Some(CaptureOptions {
        mode: p.mode,
        delay_secs: p.delay_secs,
        share: p.share,
        preview_in_editor: p.preview_in_editor,
        copy_to_clipboard: p.copy_to_clipboard,
        ..settings.capture
    })
}

fn mode_icon(m: CaptureMode) -> Icon {
    match m {
        CaptureMode::AllInOne => Icon::AllInOne,
        CaptureMode::Region => Icon::Region,
        CaptureMode::Window => Icon::Window,
        CaptureMode::Fullscreen => Icon::Fullscreen,
        CaptureMode::Scrolling => Icon::Scrolling,
        CaptureMode::Panoramic => Icon::Panoramic,
    }
}

/// The delay countdown widget. Returns true when cancelled.
fn countdown_ui(ui: &mut egui::Ui, secs: u32) -> bool {
    let mut cancel = false;
    let frame = egui::Frame::new()
        .fill(Color32::from_rgb(40, 42, 46))
        .inner_margin(10);
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(format!("Capturing in {secs}…"))
                    .size(20.0)
                    .color(Color32::WHITE),
            );
            ui.add_space(4.0);
            let b = egui::Button::new(egui::RichText::new("Cancel").color(Color32::WHITE))
                .fill(Color32::from_rgb(70, 72, 78));
            if ui.add(b).clicked() {
                cancel = true;
            }
        });
    });
    if ui.ctx().input(|i| i.key_pressed(Key::Escape)) {
        cancel = true;
    }
    ui.ctx().request_repaint_after(Duration::from_millis(200));
    cancel
}

// -------------------------------------------------------------------- overlay

enum OverlayOutcome {
    Done {
        rect: PxRect,
        source: Option<String>,
    },
    Cancel,
}

struct Overlay {
    shot: DesktopShot,
    tex: TextureHandle,
    magnifier: bool,
    /// Highlight the window under the cursor and take it on a click.
    pick_windows: bool,
    drag_start: Option<(i32, i32)>,
}

impl Overlay {
    fn new(ctx: &Context, shot: DesktopShot, magnifier: bool, pick_windows: bool) -> Self {
        let ci = egui::ColorImage::from_rgba_unmultiplied(
            [shot.image.width() as usize, shot.image.height() as usize],
            shot.image.as_raw(),
        );
        let tex = ctx.load_texture("capture-overlay", ci, TextureOptions::NEAREST);
        Self {
            shot,
            tex,
            magnifier,
            pick_windows,
            drag_start: None,
        }
    }

    /// Selection captures immediately: a drag selects a region on release.
    /// Shift + right click takes the window under the cursor. In the Window
    /// and Scrolling modes the hovered window is also highlighted and taken on
    /// a plain click.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<OverlayOutcome> {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let resp = ui.interact(full, ui.id().with("overlay"), Sense::click_and_drag());
        let painter = ui.painter();
        let b = self.shot.bounds;
        let sx = full.width() / b.width as f32;
        let sy = full.height() / b.height as f32;
        let to_px = |p: Pos2| {
            (
                (b.x as f32 + (p.x - full.min.x) / sx).round() as i32,
                (b.y as f32 + (p.y - full.min.y) / sy).round() as i32,
            )
        };
        let to_pt = |x: i32, y: i32| {
            pos2(
                full.min.x + (x - b.x) as f32 * sx,
                full.min.y + (y - b.y) as f32 * sy,
            )
        };
        let px_rect_to_pt = |r: PxRect| {
            Rect::from_min_max(
                to_pt(r.x, r.y),
                to_pt(r.x + r.width as i32, r.y + r.height as i32),
            )
        };

        painter.image(
            self.tex.id(),
            full,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return Some(OverlayOutcome::Cancel);
        }
        let hover = ctx.pointer_hover_pos();
        let hover_px = hover.map(to_px);

        let current: Option<(PxRect, Option<String>)> =
            if let (Some(start), Some(h)) = (self.drag_start, hover_px) {
                let (x0, y0) = (start.0.min(h.0), start.1.min(h.1));
                let (x1, y1) = (start.0.max(h.0), start.1.max(h.1));
                Some((
                    PxRect {
                        x: x0,
                        y: y0,
                        width: (x1 - x0).max(1) as u32,
                        height: (y1 - y0).max(1) as u32,
                    },
                    None,
                ))
            } else if let Some((x, y)) = hover_px.filter(|_| self.pick_windows) {
                match self.shot.window_at(x, y) {
                    Some(w) => w.rect.intersect(&b).map(|r| (r, Some(w.title.clone()))),
                    None => self
                        .shot
                        .monitor_at(x, y)
                        .map(|m| (m.rect, Some(m.name.clone()))),
                }
            } else {
                None
            };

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
                let lr = Rect::from_min_size(
                    sr.left_top() - vec2(0.0, g.size().y + 8.0),
                    g.size() + vec2(10.0, 6.0),
                );
                let lr = if lr.min.y < full.min.y {
                    lr.translate(vec2(0.0, g.size().y + 12.0))
                } else {
                    lr
                };
                painter.rect_filled(lr, 4, Color32::from_black_alpha(200));
                painter.galley(lr.min + vec2(5.0, 3.0), g, Color32::WHITE);
            }
            None => {
                painter.rect_filled(full, 0, dim);
            }
        }

        // Crosshair + magnifier while choosing.
        if let (Some(h), Some((px, py))) = (hover, hover_px) {
            let cross = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 160, 0, 200));
            painter.line_segment([pos2(full.min.x, h.y), pos2(full.max.x, h.y)], cross);
            painter.line_segment([pos2(h.x, full.min.y), pos2(h.x, full.max.y)], cross);
            if self.magnifier {
                self.loupe(painter, full, h, (px, py));
            }
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }

        // Pointer handling: capture right away on release / click.
        if resp.drag_started()
            && let Some(pp) = ctx.input(|i| i.pointer.press_origin())
        {
            self.drag_start = Some(to_px(pp));
        }
        if resp.drag_stopped() {
            self.drag_start = None;
            return current
                .filter(|(r, _)| r.width > 3 && r.height > 3)
                .map(|(rect, source)| OverlayOutcome::Done { rect, source });
        }
        if resp.clicked() {
            return current.map(|(rect, source)| OverlayOutcome::Done { rect, source });
        }
        // Shift + right click: capture the window under the cursor, or the
        // whole screen when pointing at the taskbar / desktop.
        if resp.secondary_clicked() && ctx.input(|i| i.modifiers.shift) {
            self.drag_start = None;
            if let Some((x, y)) = hover_px {
                return self
                    .window_or_screen(x, y)
                    .map(|(rect, source)| OverlayOutcome::Done { rect, source });
            }
        }
        None
    }

    fn window_or_screen(&self, x: i32, y: i32) -> Option<(PxRect, Option<String>)> {
        let monitor = self.shot.monitor_at(x, y).or(self.shot.primary_monitor());
        let screen = || monitor.map(|m| (m.rect, Some(m.name.clone())));
        let Some(w) = self.shot.window_at(x, y) else {
            return screen();
        };
        let title = w.title.to_lowercase();
        let looks_like_taskbar = title.contains("taskbar")
            || title.contains("taskleiste")
            || monitor.is_some_and(|m| {
                // A strip spanning (almost) the full width or height of the screen.
                let thin = w.rect.height < 120 || w.rect.width < 120;
                let spans = w.rect.width as f32 >= m.rect.width as f32 * 0.9
                    || w.rect.height as f32 >= m.rect.height as f32 * 0.9;
                thin && spans
            });
        if looks_like_taskbar {
            return screen();
        }
        w.rect
            .intersect(&self.shot.bounds)
            .map(|r| (r, Some(w.title.clone())))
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
        painter.rect_stroke(
            Rect::from_center_size(c, vec2(cell, cell)),
            0,
            Stroke::new(1.0, Color32::WHITE),
            StrokeKind::Middle,
        );
        painter.rect_stroke(
            r,
            0,
            Stroke::new(2.0, Color32::from_rgb(255, 160, 0)),
            StrokeKind::Outside,
        );
        let info = Rect::from_min_size(r.left_bottom() + vec2(0.0, 2.0), vec2(size, 20.0));
        painter.rect_filled(info, 0, Color32::from_black_alpha(200));
        painter.text(
            info.center(),
            Align2::CENTER_CENTER,
            format!("{px}, {py}"),
            FontId::monospace(12.0),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::key_name;

    #[test]
    fn key_names_get_spaces() {
        assert_eq!(key_name("PrintScreen"), "Print Screen");
        assert_eq!(key_name("Ctrl+Shift+C"), "Ctrl+Shift+C");
        assert_eq!(key_name("F12"), "F12");
    }
}
