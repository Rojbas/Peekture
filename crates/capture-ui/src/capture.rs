//! Capture: the Capture Window, the All-in-One selection overlay and the
//! (countdown →) hide → grab → select → deliver flow, including Scrolling and
//! Panoramic capture.
//!
//! While a capture runs the root window is borrowed: it becomes the delay
//! countdown widget, the full-desktop selection overlay or the Panoramic
//! control panel, and is restored afterwards. The app calls
//! [`CaptureController::overlay_ui`] instead of its normal UI whenever
//! [`CaptureController::overlay_active`] is true.

use crate::capture_stitch::{self, Job, PanelAction, ScrollAxis};
use crate::dropdown::{self, dropdown};
use crate::icons::Icon;
use crate::settings::{CaptureMode, CaptureOptions, Preset, Settings, ShareTarget};
use crate::theme::Palette;
use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Key, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
    pos2, vec2,
};
use image::RgbaImage;
use peekture_capture::{DesktopShot, PxRect};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Window title prefix; our own windows are excluded from window detection.
pub const TITLE_PREFIX: &str = "Peekture";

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
    /// The colour popup's eyedropper: the frozen desktop in a window of its
    /// own over everything; the main window stays as it is.
    Picking(Box<Overlay>),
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
    minimized: bool,
}

pub struct CaptureController {
    state: State,
    options: CaptureOptions,
    pub window_open: bool,
    tab: CaptureTab,
    /// The Image tab's selection, kept while All-in-One is chosen.
    image_mode: CaptureMode,
    /// Seconds the Time Delay switch waits when turned on.
    last_delay: u32,
    /// The presets list is shown under the card (hidden at first).
    presets_shown: bool,
    /// How far the presets drawer is open (0 shut, 1 open): the presets
    /// slide down from under the Presets bar as it opens.
    drawer_open: f32,
    /// How far the window's height has moved toward the open drawer's (0
    /// closed, 1 open): it grows before the presets come in and shrinks
    /// after they have gone.
    height_open: f32,
    /// The height last asked of the Capture program's window.
    sent_height: f32,
    /// How many presets the open drawer makes room for.
    preset_count: usize,
    /// The Capture Window was open when the capture started.
    reopen_window: bool,
    saved: Option<SavedWindow>,
    /// The root window was made borderless / moved / resized.
    reshaped: bool,
    /// Where the root window was last on the screen: minimized, it has no
    /// place and no size.
    placed: Option<Pos2>,
    /// Cloaks the root window (true) or uncloaks it: on the Capture program,
    /// which sets it ([`Self::show_root`]). True when it was done.
    pub cloak: Option<Box<dyn FnMut(bool) -> bool>>,
    /// When the root window was last hidden: it takes a moment to leave the
    /// screen.
    hidden: Option<Instant>,
    /// While the root window is cloaked ([`Self::cloak_root`]): the passes
    /// completed then, and the time (a clock of its own: hidden, the window
    /// runs no passes, and egui's time stands still).
    cloaked: Option<(u64, Instant)>,
    /// Our windows are currently excluded from screen capture.
    excluded: bool,
    /// The flow is the colour popup's eyedropper, not a capture.
    picking: bool,
    /// The root window is the Capture Window (the Capture program): after a
    /// capture it comes back only if the Capture Window should be open,
    /// instead of always (the Editor's main window).
    pub root_is_window: bool,
    /// With [`Self::root_is_window`]: Open Editor was clicked; the program
    /// takes (resets) it and asks the Editor.
    pub open_editor: bool,
    pub error: Option<String>,
    /// What the user is to know about a capture that did finish.
    pub notice: Option<String>,
}

/// It looks like a complete one, only shorter.
const CUT_SHORT: &str = "There was not enough memory for the whole capture, so it ends early. \
     What was captured until then is kept.";

impl Default for CaptureController {
    fn default() -> Self {
        Self {
            state: State::Idle,
            options: CaptureOptions::default(),
            window_open: false,
            tab: CaptureTab::default(),
            image_mode: CaptureMode::Region,
            last_delay: DEFAULT_DELAY,
            presets_shown: false,
            drawer_open: 0.0,
            height_open: 0.0,
            sent_height: WINDOW_SIZE_NO_PRESETS.y,
            preset_count: 0,
            reopen_window: false,
            saved: None,
            reshaped: false,
            placed: None,
            cloak: None,
            cloaked: None,
            hidden: None,
            excluded: false,
            picking: false,
            root_is_window: false,
            open_editor: false,
            error: None,
            notice: None,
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
                minimized: v.minimized.unwrap_or(false),
            }
        }));
        if options.delay_secs > 0 {
            self.become_countdown(ctx);
            self.state = State::Countdown {
                until: Instant::now() + Duration::from_secs(options.delay_secs as u64),
            };
        } else {
            // The countdown aside, only the Capture Window can be on screen.
            let ours = !self.root_is_window || self.reopen_window;
            self.hide_and_wait(ctx, ours);
        }
        ctx.request_repaint();
    }

    /// The colour popup's eyedropper over the whole desktop: the screen is
    /// grabbed as it is (our windows included) and shown frozen in a
    /// borderless window over all monitors ([`Self::color_pick_ui`]); a click
    /// hands the pixel's colour to the waiting colour control
    /// ([`crate::eyedropper::finish_eyedropper`]). The main window
    /// is left alone, so nothing in it moves or redraws.
    pub fn start_color_pick(&mut self, ctx: &Context) {
        if self.is_busy() {
            crate::eyedropper::cancel_eyedropper(ctx);
            return;
        }
        self.picking = true;
        self.reopen_window = self.window_open;
        let now = Instant::now();
        self.state = State::Waiting {
            until: now,
            started: now,
            rx: None,
        };
        ctx.request_repaint();
    }

    /// Hide the root window, which is on screen now.
    pub fn hide_root(&mut self, ctx: &Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        self.hidden = Some(Instant::now());
    }

    /// Hide the root window, if `shown`, and grab the screen once it is gone,
    /// also when it was hidden just before.
    fn hide_and_wait(&mut self, ctx: &Context, shown: bool) {
        if shown {
            self.hide_root(ctx);
        }
        let now = Instant::now();
        let gone = self.hidden.map(|at| at + OURS_GONE);
        let until = gone.unwrap_or(now).max(now + MENU_CLOSED);
        self.state = State::Waiting {
            until,
            started: now,
            rx: None,
        };
    }

    /// End the capture without a result, as Esc does.
    pub fn cancel(&mut self, ctx: &Context) {
        match &self.state {
            State::Scrolling { job, .. } | State::Panoramic { job: Some(job), .. } => job.cancel(),
            _ => {}
        }
        if self.picking {
            crate::eyedropper::cancel_eyedropper(ctx);
        }
        self.finish(ctx);
    }

    /// Put the root window back the way it was before the capture.
    fn finish(&mut self, ctx: &Context) {
        self.state = State::Idle;
        // The Capture Window comes back after a capture (also when the
        // capture opens in the Editor), ready for the next one
        // (`the_capture_window_stays_open_after_a_capture`).
        self.picking = false;
        self.window_open = self.reopen_window;
        if self.excluded {
            peekture_capture::exclude_own_windows_from_capture(false);
            self.excluded = false;
        }
        // Hidden first: the region picker showed as a small window with a
        // title bar while it faded out.
        let show = !self.root_is_window || self.window_open;
        if !show {
            self.hide_root(ctx);
        }
        if std::mem::take(&mut self.reshaped) {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            ctx.send_viewport_cmd(ViewportCommand::Decorations(true));
            ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
            if let Some(s) = self.saved {
                // It was minimized without them, and stayed as large as the
                // picker (`a_minimized_window_comes_back_at_its_own_size`).
                if let Some(at) = s.outer.map(|o| o.min).or(self.placed) {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(at));
                }
                let own = self.root_is_window.then(|| self.window_size());
                if let Some(size) = s.inner.map(|i| i.size()).or(own) {
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                }
                if s.maximized {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                }
            }
        }
        if show {
            self.show_root(ctx);
        }
        ctx.request_repaint();
    }

    /// Show the root window once it has been drawn at its new shape: until
    /// then it is cloaked (composed, but off the screen). Shown at once, the
    /// screen showed it for a few frames before anything was drawn at that
    /// shape: white, black or the last frame stretched, a flash before the
    /// region picker (`the_window_shows_at_a_new_shape_only_once_drawn`).
    pub fn show_root(&mut self, ctx: &Context) {
        self.cloak_root(ctx);
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.request_repaint();
    }

    /// Cloak the root window until [`Self::reveal`].
    fn cloak_root(&mut self, ctx: &Context) {
        let now = (ctx.cumulative_pass_nr(), Instant::now());
        if self.cloaked.is_some() {
            // Shaped again: count again.
            self.cloaked = Some(now);
        } else if let Some(cloak) = &mut self.cloak
            && cloak(true)
        {
            self.cloaked = Some(now);
        }
    }

    /// In the first frame of a program that starts without a window: eframe
    /// shows the window after that frame all the same, and hides it only
    /// then. In between it flashed on the screen, as the Capture button of
    /// the Editor started the program. Cloaked now, uncloaked once hidden.
    pub fn hide_at_start(&mut self, ctx: &Context) {
        self.cloak_root(ctx);
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    /// Uncloak the root window ([`Self::show_root`]) once [`DRAWN_BEFORE_SHOWN`]
    /// frames have been drawn since, or after [`CLOAK_WAIT`]
    /// when none are (the window was hidden again meanwhile).
    fn reveal(&mut self, ctx: &Context) {
        let Some((pass, since)) = self.cloaked else {
            return;
        };
        let drawn = ctx.cumulative_pass_nr().saturating_sub(pass);
        if drawn >= DRAWN_BEFORE_SHOWN || since.elapsed() > CLOAK_WAIT {
            if let Some(cloak) = &mut self.cloak {
                cloak(false);
            }
            self.cloaked = None;
        } else {
            ctx.request_repaint();
        }
    }

    /// Turn the root window into a borderless, always-on-top window at
    /// `pos` (virtual-desktop pixels) with `size` (points).
    fn reshape(&mut self, ctx: &Context, pos: (i32, i32), size: Vec2, scale: f32) {
        if self.saved.is_some_and(|s| s.maximized) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        if self.saved.is_some_and(|s| s.minimized) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
        // A borderless window that stays resizable keeps an invisible resize
        // border (winit's hit test on Windows): over the full-desktop overlay
        // that border sits on the screen edges, so the pointer there turned
        // into a resize arrow, the overlay lost the hover and a press started
        // a native resize instead of a selection.
        ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(
            pos.0 as f32 / scale,
            pos.1 as f32 / scale,
        )));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        self.show_root(ctx);
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.reshaped = true;
    }

    /// Turn the (hidden) root window into a borderless overlay over the desktop.
    fn become_overlay(&mut self, ctx: &Context, shot: &DesktopShot) {
        let b = window_over(shot.bounds);
        let scale = window_scale(ctx, shot);
        self.reshape(
            ctx,
            (b.x, b.y),
            vec2(b.width as f32 / scale, b.height as f32 / scale),
            scale,
        );
    }

    /// Show the countdown widget in the bottom-right corner of the primary monitor.
    fn become_countdown(&mut self, ctx: &Context) {
        let monitors = peekture_capture::monitors().unwrap_or_default();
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
            |m| (m.rect, scale_of(ctx, m, 1.0)),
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
        let scale = window_scale(ctx, shot);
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
        self.reveal(ctx);
        if matches!(self.state, State::Idle)
            && let Some(outer) = ctx.input(|i| i.viewport().outer_rect)
        {
            self.placed = Some(outer.min);
        }
        match &mut self.state {
            State::Countdown { until } => {
                if Instant::now() >= *until {
                    self.hide_and_wait(ctx, true);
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
            Ok(Some(done)) => {
                if done.out_of_memory {
                    self.notice = Some(CUT_SHORT.into());
                }
                Some(Captured {
                    image: done.image,
                    source,
                    options: self.options,
                })
            }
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
                let shot = peekture_capture::capture_desktop(Some(TITLE_PREFIX))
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
                if self.picking {
                    let mut ov = Overlay::new(ctx, shot, false, false);
                    ov.pick_color = true;
                    self.state = State::Picking(Box::new(ov));
                    ctx.request_repaint();
                    return None;
                }
                // Of several screens the user picks one
                // (`a_fullscreen_capture_asks_which_of_two_screens`).
                // Mirrored ones are one to the user.
                let fullscreen = self.options.mode == CaptureMode::Fullscreen;
                let mut screens = shot.monitors.iter().map(|m| m.rect);
                let first = screens.next();
                if fullscreen && screens.all(|r| Some(r) == first) {
                    let monitor = shot.active_monitor();
                    let img = monitor.and_then(|m| shot.crop(m.rect));
                    let source = monitor.map(|m| m.name.clone());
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
                let mut ov = Overlay::new(ctx, shot, self.options.magnifier, pick_windows);
                ov.scroll_arrows = offers_scroll_arrows(self.options.mode);
                ov.pick_screens = fullscreen;
                self.state = State::Selecting(Box::new(ov));
            }
            Some(Err(e)) => {
                if self.picking {
                    crate::eyedropper::cancel_eyedropper(ctx);
                }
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
                match countdown_ui(ui, left.as_secs_f32().ceil() as u32) {
                    Some(Waited::Cancel) => self.finish(&ctx),
                    Some(Waited::Skip) => self.hide_and_wait(&ctx, true),
                    None => {}
                }
                None
            }
            State::Selecting(ov) => {
                let mut outcome = None;
                egui::CentralPanel::no_frame().show(ui, |ui| outcome = ov.ui(ui));
                match outcome? {
                    OverlayOutcome::Done { rect, source } => self.selected(&ctx, rect, source),
                    OverlayOutcome::Scroll { rect, source, axis } => {
                        self.scroll(&ctx, rect, source, axis);
                        None
                    }
                    OverlayOutcome::Picked(c) => {
                        self.finish(&ctx);
                        crate::eyedropper::finish_eyedropper(&ctx, c);
                        None
                    }
                    OverlayOutcome::Cancel => {
                        self.cancel(&ctx);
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
                            peekture_capture::exclude_own_windows_from_capture(true);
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
                    PanelAction::Cancel => self.cancel(&ctx),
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

    /// The eyedropper's window over the desktop while a colour is picked;
    /// call every frame (it does nothing otherwise).
    pub fn color_pick_ui(&mut self, ctx: &Context) {
        let State::Picking(ov) = &mut self.state else {
            return;
        };
        let b = window_over(ov.shot.bounds);
        let scale = window_scale(ctx, &ov.shot);
        let builder = ViewportBuilder::default()
            .with_title(format!("{TITLE_PREFIX} Eyedropper"))
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            .with_active(true)
            .with_position(pos2(b.x as f32 / scale, b.y as f32 / scale))
            .with_inner_size(vec2(b.width as f32 / scale, b.height as f32 / scale));
        let mut outcome = None;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("peekture-eyedropper"),
            builder,
            |ui, _| {
                egui::CentralPanel::no_frame().show(ui, |ui| outcome = ov.ui(ui));
                if ui.input(|i| i.viewport().close_requested()) {
                    outcome = Some(OverlayOutcome::Cancel);
                }
            },
        );
        let Some(outcome) = outcome else {
            ctx.request_repaint();
            return;
        };
        self.state = State::Idle;
        self.picking = false;
        match outcome {
            OverlayOutcome::Picked(c) => crate::eyedropper::finish_eyedropper(ctx, c),
            _ => crate::eyedropper::cancel_eyedropper(ctx),
        }
        ctx.request_repaint();
    }

    /// Start an automatic scrolling capture of `rect`; the overlay hides.
    fn scroll(&mut self, ctx: &Context, rect: PxRect, source: Option<String>, axis: ScrollAxis) {
        self.hide_root(ctx);
        let job = capture_stitch::start_scrolling(ctx, rect, axis);
        self.state = State::Scrolling { job, source };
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
                self.scroll(ctx, rect, source, ScrollAxis::Vertical);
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

    /// The Capture Window's size: taller as the presets drawer opens.
    pub fn window_size(&self) -> Vec2 {
        vec2(
            WINDOW_SIZE_NO_PRESETS.x,
            egui::lerp(
                WINDOW_SIZE_NO_PRESETS.y..=open_height(self.preset_count),
                self.height_open,
            ),
        )
    }

    /// The tallest [`Self::window_size`] grows to: the presets drawer open
    /// with as many presets as it makes room for.
    pub const OPEN_HEIGHT: f32 = open_height(MAX_PRESET_ROWS);

    /// The Capture Window as a window of the Editor (tests, snapshots and the
    /// in-process capture flow; the Capture program draws [`Self::window_ui`]
    /// into its own main window).
    pub fn capture_window(&mut self, ctx: &Context, settings: &mut Settings) {
        if !self.window_open {
            return;
        }
        let builder = ViewportBuilder::default()
            .with_title(format!("{TITLE_PREFIX} Capture"))
            .with_inner_size(self.window_size())
            .with_min_inner_size([640.0, WINDOW_SIZE_NO_PRESETS.y])
            .with_resizable(true);
        let mut start: Option<CaptureOptions> = None;
        let mut close = false;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("peekture-capture-window"),
            builder,
            |ui, _| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                start = self.window_ui(ui, settings);
            },
        );
        if close {
            self.window_open = false;
        }
        if let Some(o) = start {
            self.start(ctx, o);
        }
    }

    /// The Capture Window's contents, filling `ui`'s window. The options to
    /// capture with when Capture or a preset was clicked. Showing or hiding
    /// the presets list resizes the window.
    pub fn window_ui(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut Settings,
    ) -> Option<CaptureOptions> {
        let ctx = ui.ctx().clone();
        let mut start: Option<CaptureOptions> = None;
        let mut open = self.drawer_open;
        self.preset_count = settings.presets.len();
        let pal = Palette::get(&ctx);
        let hotkey = key_name(&settings.capture_hotkey);
        self.tab = if settings.capture.mode == CaptureMode::AllInOne {
            CaptureTab::AllInOne
        } else {
            CaptureTab::Image
        };
        let frame = egui::Frame::new()
            .fill(pal.capture_bg)
            .inner_margin(egui::Margin {
                left: 4,
                right: 10,
                top: 8,
                bottom: 4,
            });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let o = &mut settings.capture;
            ui.horizontal_top(|ui| {
                // Left: what to capture.
                ui.vertical(|ui| {
                    ui.set_width(TAB_WIDTH);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (t, label, icon) in [
                        (CaptureTab::AllInOne, "All-in-One", Icon::AllInOne),
                        (CaptureTab::Image, "Image", Icon::Image),
                    ] {
                        if capture_tab(ui, icon, label, self.tab == t).clicked() {
                            match t {
                                CaptureTab::AllInOne if o.mode != CaptureMode::AllInOne => {
                                    self.image_mode = o.mode;
                                    o.mode = CaptureMode::AllInOne;
                                    if o.delay_secs > 0 {
                                        o.delay_secs = ALL_IN_ONE_DELAY;
                                    }
                                }
                                CaptureTab::Image if o.mode == CaptureMode::AllInOne => {
                                    o.mode = self.image_mode;
                                    if o.delay_secs > 0 {
                                        o.delay_secs = self.last_delay.max(1);
                                    }
                                }
                                _ => {}
                            }
                            // The card below shows the new tab this frame.
                            self.tab = t;
                        }
                    }
                });
                if self.card(ui, o, &hotkey) {
                    start = Some(*o);
                }
            });
            ui.add_space(4.0);
            if let Some(show) = self.presets_bar(ui, settings) {
                self.presets_shown = show;
            }
            // The presets open and close like a drawer: once the window has
            // grown they slide down from under the Presets bar, and back up
            // before it shrinks.
            open = ctx.animate_bool_with_time_and_easing(
                egui::Id::new("cw-presets-drawer"),
                self.presets_shown && self.height_open >= 1.0,
                DRAWER_SECS,
                egui::emath::easing::cubic_out,
            );
            if open > 0.0
                && let Some(o) = presets_list(ui, settings, open)
            {
                start = Some(o);
            }
        });
        self.drawer_open = open;
        self.follow_height(&ctx, self.presets_shown || open > 0.0);
        start
    }

    /// Move the window's height toward the open drawer's (`tall`) or the
    /// closed one, a little every frame.
    ///
    /// The Capture program's window takes each height at once; how it shows
    /// the frames in between is the Capture program's part (its swap chain
    /// is kept as tall as the open drawer, so a growing window uncovers
    /// what is already drawn instead of black).
    fn follow_height(&mut self, ctx: &Context, tall: bool) {
        self.height_open = ctx.animate_bool_with_time_and_easing(
            egui::Id::new("cw-window-height"),
            tall,
            HEIGHT_SECS,
            egui::emath::easing::sin_in_out,
        );
        let to = self.window_size().y;
        let moving = to != self.sent_height;
        self.sent_height = to;
        // The Capture program's window is its main window: ask it for the
        // height, keeping the width the user gave it. The Editor's Capture
        // Window (tests, snapshots) takes [`Self::window_size`] in
        // [`Self::capture_window`].
        if moving && self.root_is_window {
            let width = ctx
                .input(|i| i.viewport().inner_rect.map(|r| r.width()))
                .unwrap_or(WINDOW_SIZE_NO_PRESETS.x);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(width, to)));
        }
    }

    /// The white card: lists, switches, the Capture button and Reset.
    /// True when Capture was clicked.
    fn card(&mut self, ui: &mut egui::Ui, o: &mut CaptureOptions, hotkey: &str) -> bool {
        let pal = Palette::get(ui.ctx());
        let mut capture = false;
        let frame = egui::Frame::new()
            .fill(pal.panel)
            .corner_radius(6)
            .stroke(Stroke::new(1.0, pal.border.gamma_multiply(0.5)))
            .shadow(egui::Shadow {
                offset: [0, 1],
                blur: 4,
                spread: 0,
                color: Color32::from_black_alpha(18),
            })
            .inner_margin(egui::Margin {
                left: 6,
                right: 4,
                top: 11,
                bottom: 8,
            });
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(CARD_HEIGHT - 19.0);
            let card = ui.max_rect();
            ui.horizontal_top(|ui| {
                capture_choices(ui, o, self.tab);
                ui.add_space(34.0);
                self.capture_switches(ui, o);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    ui.allocate_ui_with_layout(
                        vec2(100.0, CARD_HEIGHT - 19.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.add_space(11.0);
                            capture = capture_button(ui, hotkey);
                        },
                    );
                });
            });
            let r = Rect::from_center_size(
                pos2(card.right() - 8.0, card.top() + 5.0),
                vec2(22.0, 22.0),
            );
            let reset = ui.interact(r, ui.id().with("cw-reset"), Sense::click());
            if reset.hovered() {
                ui.painter().rect_filled(r, 4, pal.hover);
            }
            paint_icon(ui.painter(), r.shrink(3.0), Icon::Reset, pal.icon);
            reset
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Reset"));
            if reset.on_hover_text("Reset to default settings").clicked() {
                *o = CaptureOptions::default();
                if self.tab == CaptureTab::Image {
                    o.mode = CaptureMode::Region;
                }
                self.last_delay = DEFAULT_DELAY;
            }
        });
        capture
    }

    /// The on/off options. The delay: All-in-One waits a fixed
    /// [`ALL_IN_ONE_DELAY`]; Image has Time Delay, whose chevron sets the seconds.
    fn capture_switches(&mut self, ui: &mut egui::Ui, o: &mut CaptureOptions) {
        let extras = crate::roadmap::CAPTURE_EXTRAS;
        let all_in_one = o.mode == CaptureMode::AllInOne;
        if all_in_one && o.delay_secs > 0 {
            o.delay_secs = ALL_IN_ONE_DELAY;
        } else if o.delay_secs > 0 {
            self.last_delay = o.delay_secs;
        }
        egui::Grid::new("cw-switches")
            .num_columns(3)
            .min_col_width(0.0)
            .min_row_height(20.0)
            .spacing([0.0, 16.0])
            .show(ui, |ui| {
                let label = |ui: &mut egui::Ui, text: &str, enabled: bool| {
                    option_label(ui, text, (SWITCH_LABEL_WIDTH, 20.0), enabled);
                };
                label(ui, "Preview in Editor", true);
                crate::theme::toggle_switch(ui, &mut o.preview_in_editor, true)
                    .on_hover_text("Open the capture in the editor");
                ui.end_row();
                label(ui, "Copy to Clipboard", true);
                crate::theme::toggle_switch(ui, &mut o.copy_to_clipboard, true)
                    .on_hover_text("Also copy the capture to the clipboard");
                ui.end_row();
                label(ui, &extras.label("Cursor"), false);
                crate::theme::toggle_switch(ui, &mut o.capture_cursor, false)
                    .on_disabled_hover_text(extras.hover());
                ui.end_row();
                if all_in_one {
                    label(ui, &format!("{ALL_IN_ONE_DELAY} Second Delay"), true);
                    let mut on = o.delay_secs > 0;
                    if crate::theme::toggle_switch(ui, &mut on, true)
                        .on_hover_text(format!("Wait {ALL_IN_ONE_DELAY} s before capturing"))
                        .changed()
                    {
                        o.delay_secs = if on { ALL_IN_ONE_DELAY } else { 0 };
                    }
                    ui.end_row();
                    return;
                }
                label(ui, "Time Delay", true);
                let mut on = o.delay_secs > 0;
                if crate::theme::toggle_switch(ui, &mut on, true)
                    .on_hover_text(format!("Wait {} s before capturing", self.last_delay))
                    .changed()
                {
                    o.delay_secs = if on { self.last_delay.max(1) } else { 0 };
                }
                let more = chevron_button(ui, "Time Delay settings");
                egui::Popup::from_toggle_button_response(&more)
                    .align(egui::RectAlign::BOTTOM_END)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| self.delay_popup(ui, o));
                ui.end_row();
            });
    }

    /// Time Delay: seconds to wait; Interval and Schedule are planned.
    fn delay_popup(&mut self, ui: &mut egui::Ui, o: &mut CaptureOptions) {
        let extras = crate::roadmap::CAPTURE_EXTRAS;
        ui.set_width(200.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Time Delay").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label("?").on_hover_text(
                    "Turn Time Delay on to wait before capturing, \
                     time to open a menu or move the pointer.",
                );
            });
        });
        let on = o.delay_secs > 0;
        ui.add_enabled_ui(on, |ui| {
            crate::theme::radio(ui, true, "Delay");
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let mut secs = self.last_delay;
                if ui
                    .add(crate::theme::drag_value(&mut secs, 1..=60))
                    .on_hover_text("Seconds to wait (1–60)")
                    .changed()
                {
                    self.last_delay = secs;
                    o.delay_secs = secs;
                }
                ui.label("Seconds");
            });
            for name in ["Interval", "Schedule"] {
                ui.add_enabled(
                    false,
                    crate::theme::RadioButton::new(false, extras.label(name)),
                )
                .on_disabled_hover_text(extras.hover());
            }
        })
        .response
        .on_disabled_hover_text("Turn Time Delay on first");
    }

    /// "⚙ Presets" (shows or hides the list), "+ ▾" and Open Editor.
    /// `Some(shown)` when the list was shown or hidden.
    fn presets_bar(&mut self, ui: &mut egui::Ui, settings: &mut Settings) -> Option<bool> {
        let pal = Palette::get(ui.ctx());
        let mut toggled = None;
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let (rect, presets) = ui.allocate_exact_size(vec2(80.0, 26.0), Sense::click());
            let fill = if presets.hovered() {
                pal.hover
            } else if self.presets_shown {
                pal.chrome
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 4, fill);
            if self.presets_shown {
                ui.painter()
                    .rect_stroke(rect, 4, Stroke::new(1.0, pal.border), StrokeKind::Inside);
            }
            let r =
                Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(14.0, 14.0));
            paint_icon(ui.painter(), r, Icon::Gear, pal.icon);
            ui.painter().text(
                pos2(rect.left() + 30.0, rect.center().y),
                Align2::LEFT_CENTER,
                "Presets",
                FontId::proportional(13.0),
                pal.text,
            );
            presets.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    true,
                    self.presets_shown,
                    "Presets",
                )
            });
            let presets = presets.on_hover_text(if self.presets_shown {
                "Hide the presets"
            } else {
                "Show the presets"
            });
            if presets.clicked() {
                toggled = Some(!self.presets_shown);
            }
            ui.add_space(6.0);
            let (rect, add) = ui.allocate_exact_size(vec2(30.0, 26.0), Sense::click());
            if add.hovered() {
                ui.painter().rect_filled(rect, 4, pal.hover);
            }
            let c = pos2(rect.left() + 11.0, rect.center().y);
            let pen = Stroke::new(1.5, pal.icon);
            ui.painter()
                .line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], pen);
            ui.painter()
                .line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], pen);
            let t = pos2(rect.left() + 22.0, rect.center().y - 1.0);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    t + vec2(-3.0, -1.5),
                    t + vec2(3.0, -1.5),
                    t + vec2(0.0, 2.0),
                ],
                pal.icon,
                Stroke::NONE,
            ));
            add.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "New preset")
            });
            let add = add.on_hover_text("New preset");
            dropdown::menu(&add).show(|ui| {
                if ui
                    .add(crate::theme::menu_item("New Preset from Current Settings"))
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
                    self.presets_shown = true;
                    ui.close();
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let open = ui
                    .add(egui::Button::new("Open Editor").frame(false))
                    .on_hover_text("Show the editor window");
                let r = Rect::from_center_size(
                    pos2(open.rect.left() - 10.0, open.rect.center().y),
                    vec2(15.0, 15.0),
                );
                paint_icon(ui.painter(), r, Icon::Edit, pal.icon);
                if open.clicked() && self.root_is_window {
                    // The Editor is another program: the Capture program asks it.
                    self.open_editor = true;
                } else if open.clicked() {
                    let root = ViewportId::ROOT;
                    ui.ctx()
                        .send_viewport_cmd_to(root, ViewportCommand::Minimized(false));
                    ui.ctx()
                        .send_viewport_cmd_to(root, ViewportCommand::Visible(true));
                    ui.ctx().send_viewport_cmd_to(root, ViewportCommand::Focus);
                }
                ui.add_space(20.0);
            });
        });
        toggled
    }
}

/// Capture Window size (points) with the presets hidden: the reference app's
/// width, less its own title row. The presets drawer adds [`open_height`].
const WINDOW_SIZE_NO_PRESETS: Vec2 = vec2(730.0, 200.0);
/// The most presets the open drawer makes room for; more scroll.
const MAX_PRESET_ROWS: usize = 8;
/// Room the open drawer adds besides its rows: above the list, under the
/// Presets bar, and below its last row.
const PRESETS_PAD: f32 = 16.0;

/// The Capture Window's height with the presets drawer open for `presets`
/// presets: every one shows, up to [`MAX_PRESET_ROWS`].
const fn open_height(presets: usize) -> f32 {
    let rows = if presets < 1 {
        1
    } else if presets > MAX_PRESET_ROWS {
        MAX_PRESET_ROWS
    } else {
        presets
    };
    WINDOW_SIZE_NO_PRESETS.y + rows as f32 * PRESET_ROW + PRESETS_PAD
}
const TAB_WIDTH: f32 = 70.0;
const CARD_HEIGHT: f32 = 152.0;
const SWITCH_LABEL_WIDTH: f32 = 155.0;
/// Seconds the Time Delay switch (Image) waits until set otherwise.
pub const DEFAULT_DELAY: u32 = 5;
/// Seconds All-in-One's delay switch waits.
pub const ALL_IN_ONE_DELAY: u32 = 3;
/// How long the presets take to slide in or out.
const DRAWER_SECS: f32 = 0.22;
/// How long the window's height takes to move to the open drawer's or back.
const HEIGHT_SECS: f32 = 0.22;
/// A preset's row height.
const PRESET_ROW: f32 = 30.0;
/// Frames drawn before the cloaked root window shows
/// ([`CaptureController::show_root`]): the first may be the frame that
/// asked for the new shape, still at the old one, and the last may still
/// be on its way to the screen.
const DRAWN_BEFORE_SHOWN: u64 = 3;
/// How long a window of ours that is hidden takes to leave the screen: it
/// fades out.
const OURS_GONE: Duration = Duration::from_millis(350);
/// With none of our windows to hide: until the menu or button that asked for
/// the capture is drawn closed.
const MENU_CLOSED: Duration = Duration::from_millis(100);
/// How long the root window stays cloaked when no frames are drawn.
const CLOAK_WAIT: Duration = Duration::from_millis(500);

/// An icon at the editor toolbar's line weight, so the Capture Window's
/// icons look like the editor's.
fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    crate::icons::paint_weight(painter, rect, icon, color, crate::icons::BOLD);
}

/// A Capture Window tab: an icon over its name; the chosen one's icon sits
/// on an accent square.
fn capture_tab(ui: &mut egui::Ui, icon: Icon, label: &str, selected: bool) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(TAB_WIDTH, 46.0), Sense::click());
    let at = Rect::from_center_size(pos2(rect.center().x, rect.top() + 14.0), vec2(26.0, 26.0));
    let color = if selected {
        ui.painter().rect_filled(at, 4, pal.accent);
        pal.on_accent
    } else {
        if resp.hovered() {
            ui.painter().rect_filled(at, 4, pal.hover);
        }
        pal.icon
    };
    paint_icon(ui.painter(), at.shrink(4.0), icon, color);
    ui.painter().text(
        pos2(rect.center().x, rect.bottom() - 8.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        pal.text,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
    });
    resp
}

/// A planned entry in a list: greyed out, named with its milestone.
fn planned_choice(ui: &mut egui::Ui, planned: crate::roadmap::Planned, name: &str) {
    let pal = Palette::get(ui.ctx());
    let size = vec2(ui.available_width(), dropdown::ROW);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let text = planned.label(name);
    ui.painter().text(
        pos2(rect.left() + 30.0, rect.center().y),
        Align2::LEFT_CENTER,
        &text,
        FontId::proportional(13.0),
        pal.text_dim,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, false, &text));
    resp.on_hover_text(planned.hover());
}

/// A left-aligned option name in a fixed-width cell.
fn option_label(ui: &mut egui::Ui, text: &str, (width, h): (f32, f32), enabled: bool) {
    let pal = Palette::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, enabled, text));
    let color = if enabled { pal.text } else { pal.text_dim };
    ui.painter().text(
        r.left_center(),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        color,
    );
}

/// A small "›" button; its popup opens to the right.
fn chevron_button(ui: &mut egui::Ui, name: &str) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3, pal.hover);
    }
    let c = rect.center();
    ui.painter().line(
        vec![
            pos2(c.x - 2.5, c.y - 5.0),
            pos2(c.x + 2.5, c.y),
            pos2(c.x - 2.5, c.y + 5.0),
        ],
        Stroke::new(1.6, pal.icon),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    resp.on_hover_text(name)
}

/// A list entry with its icon, for the Selection list.
fn icon_choice(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    text: &str,
    selected: bool,
) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let size = vec2(ui.available_width(), dropdown::ROW);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0, pal.accent_soft);
    } else if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 0, pal.hover);
    }
    dropdown::focus_mark(ui, rect, &resp);
    let r = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(16.0, 16.0));
    if let Some(icon) = icon {
        paint_icon(ui.painter(), r, icon, pal.icon);
    }
    ui.painter().text(
        pos2(rect.left() + 30.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        pal.text,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, text)
    });
    resp
}

/// Selection, Effects and Share lists. All-in-One picks the selection as
/// you go and has no Effects.
fn capture_choices(ui: &mut egui::Ui, o: &mut CaptureOptions, tab: CaptureTab) {
    let extras = crate::roadmap::CAPTURE_EXTRAS;
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 24.0;
        egui::Grid::new("cw-grid")
            .num_columns(2)
            .min_col_width(0.0)
            .spacing([0.0, 10.0])
            .show(ui, |ui| {
                let label =
                    |ui: &mut egui::Ui, text: &str| option_label(ui, text, (87.0, 24.0), true);
                label(ui, "Selection:");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.add_enabled_ui(tab == CaptureTab::Image, |ui| {
                        dropdown(ui, "cw-sel", o.mode.name(), 138.0, |ui| {
                            for m in [
                                CaptureMode::Region,
                                CaptureMode::Window,
                                CaptureMode::Fullscreen,
                                CaptureMode::Scrolling,
                                CaptureMode::Panoramic,
                                CaptureMode::GrabText,
                            ] {
                                if icon_choice(ui, Some(mode_icon(m)), m.name(), o.mode == m)
                                    .clicked()
                                {
                                    o.mode = m;
                                    ui.close();
                                }
                            }
                            ui.separator();
                            ui.menu_button("Advanced", |ui| {
                                for name in ["Object", "Multiple Area", "Menu", "Freehand", "File"]
                                {
                                    extras.menu_item(ui, name, "");
                                }
                            });
                        });
                    })
                    .response
                    .on_disabled_hover_text(
                        "All-in-One picks a region, window or screen as you go",
                    );
                    selection_options(ui, o);
                });
                ui.end_row();
                if tab == CaptureTab::Image {
                    label(ui, "Effects:");
                    dropdown(ui, "cw-effects", "None", 164.0, |ui| {
                        ui.set_min_width(190.0);
                        let _ = icon_choice(ui, None, "None", true);
                        ui.separator();
                        for name in ["Border", "Edges", "Shadow", "Caption", "Watermark", "Color"] {
                            planned_choice(ui, extras, name);
                        }
                    })
                    .on_hover_text("Effects added to every capture");
                    ui.end_row();
                }
                label(ui, "Share:");
                dropdown(ui, "cw-share", o.share.name(), 164.0, |ui| {
                    ui.set_min_width(190.0);
                    for (s, icon) in [
                        (ShareTarget::None, None),
                        (ShareTarget::Clipboard, Some(Icon::Clipboard)),
                        (ShareTarget::File, Some(Icon::Save)),
                    ] {
                        if icon_choice(ui, icon, s.name(), o.share == s).clicked() {
                            o.share = s;
                            ui.close();
                        }
                    }
                    ui.separator();
                    planned_choice(ui, crate::roadmap::PRINTING, "Printer");
                    for name in ["Program", "Email"] {
                        planned_choice(ui, crate::roadmap::CLOUD, name);
                    }
                })
                .on_hover_text("Where the capture goes as well");
                ui.end_row();
            });
    });
}

/// The ⚙ beside Selection: options of the selection itself.
fn selection_options(ui: &mut egui::Ui, o: &mut CaptureOptions) {
    let pal = Palette::get(ui.ctx());
    let (r, gear) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if gear.hovered() {
        ui.painter().rect_filled(r, 4, pal.hover);
    }
    paint_icon(ui.painter(), r.shrink(5.0), Icon::Gear, pal.icon);
    gear.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Selection options")
    });
    let gear = gear.on_hover_text("Selection options");
    egui::Popup::from_toggle_button_response(&gear)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(240.0);
            ui.horizontal(|ui| {
                ui.label("Show Magnifier");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    crate::theme::toggle_switch(ui, &mut o.magnifier, true)
                        .on_hover_text("A zoomed view of the pixels under the pointer");
                });
            });
            let hint = match o.mode {
                CaptureMode::Scrolling => Some(
                    "Scrolling: pick a window or region; it is scrolled to the end \
                     automatically. Move the mouse to stop early.",
                ),
                CaptureMode::Panoramic => Some(
                    "Panoramic: pick a region, press Start, then scroll or pan it \
                     yourself. Press Stop when done.",
                ),
                CaptureMode::GrabText => Some(
                    "Grab Text: pick a region, or click an arrow to scroll a window; \
                     its text opens in the Editor, ready to copy.",
                ),
                _ => None,
            };
            if let Some(h) = hint {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(h).small().color(pal.text_dim));
            }
        });
}

/// The big red round Capture button with its hotkey; true when clicked.
fn capture_button(ui: &mut egui::Ui, hotkey: &str) -> bool {
    let pal = Palette::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(82.0, 82.0), Sense::click());
    let c = if resp.hovered() {
        pal.capture_red.gamma_multiply(0.88)
    } else {
        pal.capture_red
    };
    let ring = Color32::from_rgb(
        pal.capture_red.r() / 4 * 3,
        pal.capture_red.g() / 4 * 3,
        pal.capture_red.b() / 4 * 3,
    );
    ui.painter()
        .circle(rect.center(), 40.0, c, Stroke::new(1.5, ring));
    // Slightly bold: drawn twice, half a point apart.
    for dx in [0.0, 0.5] {
        ui.painter().text(
            rect.center() + vec2(dx, 0.0),
            Align2::CENTER_CENTER,
            "Capture",
            FontId::proportional(14.0),
            Color32::WHITE,
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Capture"));
    let clicked = resp.on_hover_text(format!("Capture ({hotkey})")).clicked();
    ui.add_space(2.0);
    ui.label(egui::RichText::new(hotkey).size(13.0).color(pal.text_dim));
    clicked
}
// ------------------------------------------------------------ window

/// "PrintScreen" → "Print Screen": a key name as people write it.
pub fn key_name(key: &str) -> String {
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

/// Presets: click one to capture with it; ⚙ renames or deletes it.
/// `open` (0 to 1) is how far the drawer is open: the list slides down from
/// under the Presets bar as it opens, and back up as it closes.
fn presets_list(ui: &mut egui::Ui, settings: &mut Settings, open: f32) -> Option<CaptureOptions> {
    let pal = Palette::get(ui.ctx());
    let extras = crate::roadmap::CAPTURE_EXTRAS;
    let mut run = None;
    let mut remove = None;
    // Hidden above the list's top edge, which clips it: as much of the list
    // as shows when open.
    let hidden = (1.0 - open)
        * (settings.presets.len() as f32 * PRESET_ROW).min(ui.available_height().max(0.0));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(-hidden);
            for (i, p) in settings.presets.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.set_min_height(PRESET_ROW);
                    ui.add_space(26.0);
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    paint_icon(ui.painter(), r, mode_icon(p.mode), pal.icon);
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
                        paint_icon(ui.painter(), gr.shrink(3.0), Icon::Gear, pal.icon);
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
        // The Editor's Grab Text tool.
        CaptureMode::GrabText => Icon::Tool(peekture_engine::Tool::GrabText),
    }
}

/// What was clicked during the countdown.
enum Waited {
    Cancel,
    /// Capture now.
    Skip,
}

/// The delay countdown widget.
fn countdown_ui(ui: &mut egui::Ui, secs: u32) -> Option<Waited> {
    let mut chosen = None;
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
        });
        let gap = 8.0;
        let size = vec2((ui.available_width() - gap) / 2.0, 26.0);
        let button = |ui: &mut egui::Ui, text: &str| {
            let b = egui::Button::new(egui::RichText::new(text).color(Color32::WHITE))
                .fill(Color32::from_rgb(70, 72, 78))
                .min_size(size);
            ui.add(b).clicked()
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if button(ui, "Skip") {
                chosen = Some(Waited::Skip);
            }
            if button(ui, "Cancel") {
                chosen = Some(Waited::Cancel);
            }
        });
    });
    if ui.ctx().input(|i| i.key_pressed(Key::Escape)) {
        chosen = Some(Waited::Cancel);
    }
    ui.ctx().request_repaint_after(Duration::from_millis(200));
    chosen
}

// -------------------------------------------------------------------- overlay

enum OverlayOutcome {
    Done {
        rect: PxRect,
        source: Option<String>,
    },
    /// One of the scroll arrows of the window under the pointer.
    Scroll {
        rect: PxRect,
        source: Option<String>,
        axis: ScrollAxis,
    },
    /// The eyedropper's pick.
    Picked(peekture_doc::Color),
    Cancel,
}

struct Overlay {
    shot: DesktopShot,
    tex: TextureHandle,
    magnifier: bool,
    /// Highlight the window under the cursor and take it on a click.
    pick_windows: bool,
    /// Highlight the screen under the cursor and take it on a click.
    pick_screens: bool,
    drag_start: Option<(i32, i32)>,
    /// The eyedropper: no selection, a click picks the pixel's colour.
    pick_color: bool,
    /// Arrows at the edges of the window under the pointer start an
    /// automatic scrolling capture of it ([`offers_scroll_arrows`]).
    scroll_arrows: bool,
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
            pick_screens: false,
            drag_start: None,
            pick_color: false,
            scroll_arrows: false,
        }
    }

    /// Selection captures immediately: a drag selects a region on release.
    /// Shift + right click takes the window under the cursor. In the Window
    /// and Scrolling modes the hovered window is also highlighted and taken on
    /// a plain click.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<OverlayOutcome> {
        let ctx = ui.ctx().clone();
        let full = on_screen(ui.max_rect(), ctx.pixels_per_point());
        let resp = ui.interact(full, ui.id().with("overlay"), Sense::click_and_drag());
        let painter = ui.painter();
        let b = self.shot.bounds;
        let sx = full.width() / b.width as f32;
        let sy = full.height() / b.height as f32;
        // Clamped onto the desktop: a selection may end one past the last
        // pixel (it then includes the last row / column).
        let to_px = |p: Pos2| {
            clamp_to_bounds(
                b,
                (
                    (b.x as f32 + (p.x - full.min.x) / sx).round() as i32,
                    (b.y as f32 + (p.y - full.min.y) / sy).round() as i32,
                ),
                true,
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
        // The pixel under the pointer, for window / monitor lookups and the
        // loupe: at the right / bottom screen edge `hover_px` is one past the
        // desktop, where no window or monitor would be found.
        let hover_pixel = hover_px.map(|p| clamp_to_bounds(b, p, false));
        if self.pick_color {
            return self.pick_ui(&ctx, painter, &resp, full, hover.zip(hover_pixel));
        }

        let current: Option<(PxRect, Option<String>)> = if self.pick_screens {
            hover_pixel
                .and_then(|(x, y)| self.shot.monitor_at(x, y))
                .map(|m| (m.rect, Some(m.name.clone())))
        } else if let (Some(start), Some(h)) = (self.drag_start, hover_px) {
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
        } else if let Some((x, y)) = hover_pixel.filter(|_| self.pick_windows) {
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

        // The scroll arrows of the window under the pointer; while the
        // pointer is on one, that window is what gets captured.
        let arrows = if self.scroll_arrows && self.drag_start.is_none() {
            hover_pixel
                .and_then(|(x, y)| self.window_under(x, y))
                .map(|(r, source)| (r, source, scroll_arrows(px_rect_to_pt(r))))
                .filter(|(_, _, a)| !a.is_empty())
        } else {
            None
        };
        let on_arrow = arrows.as_ref().and_then(|(r, source, a)| {
            let h = hover?;
            a.iter()
                .find(|(_, c)| c.distance(h) <= ARROW_RADIUS)
                .map(|(axis, _)| (*axis, *r, source.clone()))
        });
        let current = match &on_arrow {
            Some((_, r, source)) => Some((*r, source.clone())),
            None => current,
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
                let lr = if lr.min.y < full.min.y || self.pick_screens {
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

        if let Some((_, _, a)) = &arrows {
            let on = on_arrow.as_ref().map(|(axis, ..)| *axis);
            for (axis, c) in a {
                paint_scroll_arrow(painter, *c, *axis, on == Some(*axis));
            }
        }

        // Crosshair + magnifier while choosing (a hand on a scroll arrow).
        if on_arrow.is_some() || self.pick_screens {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        } else if let (Some(h), Some((px, py))) = (hover, hover_pixel) {
            let cross = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 160, 0, 200));
            painter.line_segment([pos2(full.min.x, h.y), pos2(full.max.x, h.y)], cross);
            painter.line_segment([pos2(h.x, full.min.y), pos2(h.x, full.max.y)], cross);
            if self.magnifier {
                self.loupe(painter, full, h, (px, py));
            }
            ctx.set_cursor_icon(CursorIcon::Crosshair);
        }

        // Pointer handling: capture right away on release / click.
        let on_arrow_now = on_arrow.is_some();
        if let Some((axis, rect, source)) = on_arrow
            && (resp.clicked() || resp.drag_stopped_by(PointerButton::Primary))
        {
            self.drag_start = None;
            return Some(OverlayOutcome::Scroll { rect, source, axis });
        }
        if resp.drag_started_by(PointerButton::Primary)
            && !on_arrow_now
            && !self.pick_screens
            && let Some(pp) = ctx.input(|i| i.pointer.press_origin())
        {
            self.drag_start = Some(to_px(pp));
        }
        if resp.drag_stopped_by(PointerButton::Primary) {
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
            if self.pick_screens {
                return current.map(|(rect, source)| OverlayOutcome::Done { rect, source });
            }
            if let Some((x, y)) = hover_pixel {
                return self
                    .window_or_screen(x, y)
                    .map(|(rect, source)| OverlayOutcome::Done { rect, source });
            }
        }
        None
    }

    /// The eyedropper over the frozen desktop: a crosshair and, beside it,
    /// the colour under the pointer with its hex value and name.
    fn pick_ui(
        &self,
        ctx: &Context,
        painter: &egui::Painter,
        resp: &egui::Response,
        full: Rect,
        hover: Option<(Pos2, (i32, i32))>,
    ) -> Option<OverlayOutcome> {
        if resp.secondary_clicked() {
            return Some(OverlayOutcome::Cancel);
        }
        let (at, (px, py)) = hover?;
        let b = self.shot.bounds;
        let c = self
            .shot
            .image
            .get_pixel_checked((px - b.x) as u32, (py - b.y) as u32)
            .map(|p| peekture_doc::Color::rgb(p[0], p[1], p[2]))?;
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        if resp.clicked() {
            return Some(OverlayOutcome::Picked(c));
        }
        crate::eyedropper::paint_pick_chip(painter, full, at, c);
        None
    }

    fn window_or_screen(&self, x: i32, y: i32) -> Option<(PxRect, Option<String>)> {
        self.window_under(x, y).or_else(|| {
            let monitor = self.shot.monitor_at(x, y).or(self.shot.primary_monitor());
            monitor.map(|m| (m.rect, Some(m.name.clone())))
        })
    }

    /// The window under a point, on the desktop; `None` over the desktop
    /// itself or the taskbar.
    fn window_under(&self, x: i32, y: i32) -> Option<(PxRect, Option<String>)> {
        let monitor = self.shot.monitor_at(x, y).or(self.shot.primary_monitor());
        let w = self.shot.window_at(x, y)?;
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
            return None;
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

/// Whether the selection overlay of `mode` puts scroll arrows on the window
/// under the pointer: in the modes where a region is picked by hand, Region
/// and Grab Text (`only_region_selection_offers_scroll_arrows`).
fn offers_scroll_arrows(mode: CaptureMode) -> bool {
    matches!(mode, CaptureMode::Region | CaptureMode::GrabText)
}

/// Radius of a scroll arrow (points).
const ARROW_RADIUS: f32 = 22.0;
/// Room between a scroll arrow and the window's edge (points).
const ARROW_MARGIN: f32 = 10.0;
/// The arrows' orange.
const ARROW_FILL: Color32 = Color32::from_rgb(255, 140, 0);

/// The scroll arrows of a window whose rectangle is `r` (points): at the
/// middle of the right edge (horizontal), the middle of the bottom edge
/// (vertical) and the bottom-right corner (both), inside the window. None
/// when the window is too small to hold them apart.
fn scroll_arrows(r: Rect) -> Vec<(ScrollAxis, Pos2)> {
    let room = 2.0 * (ARROW_RADIUS + ARROW_MARGIN);
    if r.width() < 3.0 * room || r.height() < 3.0 * room {
        return Vec::new();
    }
    let right = r.max.x - ARROW_MARGIN - ARROW_RADIUS;
    let bottom = r.max.y - ARROW_MARGIN - ARROW_RADIUS;
    vec![
        (ScrollAxis::Horizontal, pos2(right, r.center().y)),
        (ScrollAxis::Vertical, pos2(r.center().x, bottom)),
        (ScrollAxis::Both, pos2(right, bottom)),
    ]
}

/// An orange disc with a white arrow pointing the way the capture scrolls;
/// `hot` (pointer on it): a white ring and what it does, beside it.
fn paint_scroll_arrow(painter: &egui::Painter, c: Pos2, axis: ScrollAxis, hot: bool) {
    painter.circle_filled(
        c + vec2(0.0, 2.0),
        ARROW_RADIUS,
        Color32::from_black_alpha(70),
    );
    let fill = if hot {
        Color32::from_rgb(255, 165, 40)
    } else {
        ARROW_FILL
    };
    painter.circle_filled(c, ARROW_RADIUS, fill);
    if hot {
        painter.circle_stroke(c, ARROW_RADIUS + 1.5, Stroke::new(2.0, Color32::WHITE));
    }
    let dir = match axis {
        ScrollAxis::Horizontal => vec2(1.0, 0.0),
        ScrollAxis::Vertical => vec2(0.0, 1.0),
        ScrollAxis::Both => vec2(1.0, 1.0).normalized(),
    };
    let side = vec2(-dir.y, dir.x);
    let len = ARROW_RADIUS * 0.55;
    let tip = c + dir * len;
    let tail = c - dir * len;
    let head = ARROW_RADIUS * 0.42;
    let ink = Stroke::new(4.5, Color32::WHITE);
    painter.line_segment([tail, tip - dir * (head * 0.6)], ink);
    painter.add(egui::Shape::convex_polygon(
        vec![
            tip + dir * 1.5,
            tip - dir * head + side * head,
            tip - dir * head - side * head,
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
    if hot {
        let g = painter.layout_no_wrap(
            axis.tooltip().to_owned(),
            FontId::proportional(13.0),
            Color32::WHITE,
        );
        let size = g.size() + vec2(14.0, 8.0);
        // Left of the arrow (it sits at the window's right or bottom edge),
        // above it for the bottom one.
        let min = match axis {
            ScrollAxis::Vertical => pos2(c.x - size.x / 2.0, c.y - ARROW_RADIUS - 8.0 - size.y),
            _ => pos2(c.x - ARROW_RADIUS - 8.0 - size.x, c.y - size.y / 2.0),
        };
        let r = Rect::from_min_size(min, size);
        painter.rect_filled(r, 4, Color32::from_black_alpha(210));
        painter.galley(r.min + vec2(7.0, 4.0), g, Color32::WHITE);
    }
}

/// Windows moves the content of a window without a title bar one pixel down
/// (winit makes room for its shadow), over the window's own lower edge. The
/// row above is still a title bar: a press there moved the window.
const SHIFTED: bool = cfg!(windows);

/// The window whose content covers `b`, from its first row to its last
/// (`the_picker_covers_the_first_and_the_last_row`): where, and how large. The
/// last row of its content is below the screen, see [`on_screen`].
fn window_over(b: PxRect) -> PxRect {
    PxRect {
        y: b.y.saturating_sub(i32::from(SHIFTED)),
        height: b.height.saturating_add(u32::from(SHIFTED)),
        ..b
    }
}

/// The part of the content `all` (points) of a [`window_over`] the desktop
/// that is on the screen.
fn on_screen(all: Rect, pixels_per_point: f32) -> Rect {
    let below = if SHIFTED { 1.0 / pixels_per_point } else { 0.0 };
    Rect::from_min_max(all.min, pos2(all.max.x, all.max.y - below))
}

/// How many of the image's pixels a point of our window is.
fn window_scale(ctx: &Context, shot: &DesktopShot) -> f32 {
    shot.primary_monitor()
        .map_or(1.0, |m| scale_of(ctx, m, shot.per_unit))
}

/// How many pixels a point of our window is on `m`, with windows placed in
/// units of `per_unit` pixels. On Linux the window knows better than the
/// monitor, whose scale may be another or not to be had.
fn scale_of(ctx: &Context, m: &peekture_capture::MonitorInfo, per_unit: f32) -> f32 {
    let window = ctx
        .native_pixels_per_point()
        .filter(|_| cfg!(target_os = "linux"));
    window.map_or(m.scale, |w| w * per_unit).max(0.5)
}

/// Clamp a virtual-desktop point onto `b`. With `past_end` the far edge may
/// be one past the last pixel (the exclusive end of a selection); without it
/// the point lands on a pixel of `b`, so lookups still find what is under the
/// pointer at the right / bottom screen edge.
fn clamp_to_bounds(b: PxRect, (x, y): (i32, i32), past_end: bool) -> (i32, i32) {
    let back = i32::from(!past_end);
    let max_x = b.x.saturating_add(b.width as i32 - back).max(b.x);
    let max_y = b.y.saturating_add(b.height as i32 - back).max(b.y);
    (x.max(b.x).min(max_x), y.max(b.y).min(max_y))
}

#[cfg(test)]
mod tests {
    use super::{PxRect, clamp_to_bounds, key_name};
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn edge_points_stay_on_the_desktop() {
        // Two monitors side by side, the left one at negative coordinates.
        let b = PxRect {
            x: -1920,
            y: 0,
            width: 3840,
            height: 1080,
        };
        // Inside: unchanged.
        assert_eq!(clamp_to_bounds(b, (10, 20), false), (10, 20));
        // Right / bottom edge: a selection may end past the last pixel, a
        // lookup lands on it.
        assert_eq!(clamp_to_bounds(b, (1920, 1080), true), (1920, 1080));
        assert_eq!(clamp_to_bounds(b, (1920, 1080), false), (1919, 1079));
        assert!(b.contains(1919, 1079));
        // Beyond the desktop (pointer pushed into a corner, rounding).
        assert_eq!(clamp_to_bounds(b, (5000, 5000), true), (1920, 1080));
        assert_eq!(clamp_to_bounds(b, (-5000, -3), false), (-1920, 0));
        // A degenerate snapshot does not panic.
        let empty = PxRect {
            x: 5,
            y: 5,
            width: 0,
            height: 0,
        };
        assert_eq!(clamp_to_bounds(empty, (0, 9), false), (5, 5));
    }

    /// It is kept, and the user is told that it is not the whole page.
    #[test]
    fn a_capture_cut_short_by_memory_says_so() {
        use super::{CaptureController, capture_stitch::Stitched};
        let ctx = egui::Context::default();
        for out_of_memory in [true, false] {
            let mut c = CaptureController::default();
            let image = image::RgbaImage::new(3, 2);
            let done = Stitched {
                image,
                out_of_memory,
            };
            let kept = c.deliver(&ctx, Ok(Some(done)), None);
            assert_eq!(kept.map(|k| k.image.dimensions()), Some((3, 2)));
            assert_eq!(c.notice.is_some(), out_of_memory);
            assert!(c.error.is_none());
        }
    }

    #[test]
    fn the_capture_window_stays_open_after_a_capture() {
        use super::{CaptureController, CaptureOptions};
        let ctx = egui::Context::default();
        for preview_in_editor in [true, false] {
            let mut c = CaptureController {
                window_open: true,
                root_is_window: true,
                ..CaptureController::default()
            };
            let options = CaptureOptions {
                preview_in_editor,
                ..CaptureOptions::default()
            };
            c.start(&ctx, options);
            assert!(!c.window_open, "hidden while capturing");
            c.finish(&ctx);
            assert!(
                c.window_open,
                "back after the capture (preview {preview_in_editor})"
            );
        }
        // Closed before the capture: stays closed.
        let mut c = CaptureController::default();
        c.start(&ctx, CaptureOptions::default());
        c.finish(&ctx);
        assert!(!c.window_open);
    }

    #[test]
    fn a_minimized_window_comes_back_at_its_own_size() {
        use egui::ViewportCommand as Cmd;
        let ctx = egui::Context::default();
        let mut c = super::CaptureController {
            window_open: true,
            root_is_window: true,
            ..super::CaptureController::default()
        };
        // One frame of the window as the system reports it.
        let mut frame = |outer, minimized, run: &dyn Fn(&mut super::CaptureController, &_)| {
            let mut raw = egui::RawInput::default();
            let window = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
            window.outer_rect = outer;
            window.inner_rect = outer;
            window.minimized = Some(minimized);
            let mut sent = Vec::new();
            let mut out = ctx.run_ui(raw, |ui| {
                run(&mut c, ui.ctx());
                sent = ui.ctx().viewport(|v| v.commands.clone());
            });
            out.textures_delta.clear();
            sent
        };
        let at = egui::pos2(300.0, 200.0);
        let shown = egui::Rect::from_min_size(at, super::WINDOW_SIZE_NO_PRESETS);
        frame(Some(shown), false, &|c, ctx| drop(c.logic(ctx)));
        let sent = frame(None, true, &|c, ctx| {
            c.start(ctx, super::CaptureOptions::default());
            c.become_overlay(ctx, &two_screens(2));
        });
        assert!(sent.contains(&Cmd::Minimized(false)), "{sent:?}");
        let sent = frame(None, false, &|c, ctx| c.finish(ctx));
        assert!(sent.contains(&Cmd::OuterPosition(at)), "{sent:?}");
        let own = Cmd::InnerSize(super::WINDOW_SIZE_NO_PRESETS);
        assert!(sent.contains(&own), "{sent:?}");
    }

    /// With the Capture Window closed there is nothing to wait for but the
    /// menu that asked: the picker came a third of a second late.
    #[test]
    fn a_capture_waits_only_for_windows_that_are_open() {
        use super::{CaptureController, CaptureOptions, Duration, MENU_CLOSED, OURS_GONE, State};
        let ctx = egui::Context::default();
        for (root_is_window, window_open, wait) in [
            (true, false, MENU_CLOSED),
            (true, true, OURS_GONE),
            // The Editor's own window makes way.
            (false, false, OURS_GONE),
        ] {
            let mut c = CaptureController {
                window_open,
                root_is_window,
                ..CaptureController::default()
            };
            c.start(&ctx, CaptureOptions::default());
            let State::Waiting { until, started, .. } = c.state else {
                panic!("not waiting");
            };
            let waits = until - started;
            let near = Duration::from_millis(50);
            assert!(
                waits <= wait && waits + near > wait,
                "{root_is_window} {window_open}: {waits:?}"
            );
        }
        // Asked for right after the window was closed, and after a countdown.
        let mut c = CaptureController {
            root_is_window: true,
            ..CaptureController::default()
        };
        c.hide_root(&ctx);
        c.start(&ctx, CaptureOptions::default());
        assert!(
            matches!(c.state, State::Waiting { until, started, .. } if until - started > MENU_CLOSED)
        );
        let mut c = CaptureController {
            root_is_window: true,
            state: State::Countdown {
                until: std::time::Instant::now(),
            },
            ..CaptureController::default()
        };
        let _ = c.logic(&ctx);
        assert!(
            matches!(c.state, State::Waiting { until, started, .. } if until - started > MENU_CLOSED)
        );
    }

    /// Back at its own shape before it was hidden, the region picker showed as
    /// a small window with a title bar as it faded out.
    #[test]
    fn the_picker_is_hidden_before_it_gets_its_old_shape_back() {
        use super::CaptureController;
        let ctx = egui::Context::default();
        let mut c = CaptureController {
            root_is_window: true,
            reshaped: true,
            ..CaptureController::default()
        };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| c.finish(ui.ctx()));
        out.textures_delta.clear();
        let commands: Vec<_> = out
            .viewport_output
            .values()
            .flat_map(|v| v.commands.clone())
            .collect();
        let at = |c| commands.iter().position(|x| *x == c);
        let hidden = at(egui::ViewportCommand::Visible(false));
        assert!(hidden.is_some(), "{commands:?}");
        assert!(
            hidden < at(egui::ViewportCommand::Decorations(true)),
            "{commands:?}"
        );
    }

    #[test]
    fn only_region_selection_offers_scroll_arrows() {
        use super::{CaptureMode, offers_scroll_arrows};
        for (mode, arrows) in [
            (CaptureMode::Region, true),
            (CaptureMode::GrabText, true),
            (CaptureMode::AllInOne, false),
            (CaptureMode::Scrolling, false),
            (CaptureMode::Window, false),
            (CaptureMode::Fullscreen, false),
            (CaptureMode::Panoramic, false),
        ] {
            assert_eq!(offers_scroll_arrows(mode), arrows, "{mode:?}");
        }
    }

    #[test]
    fn scroll_arrows_sit_inside_the_window_and_need_room() {
        use super::{ARROW_RADIUS, ScrollAxis, scroll_arrows};
        let r = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(600.0, 400.0));
        let a = scroll_arrows(r);
        let axes: Vec<ScrollAxis> = a.iter().map(|(axis, _)| *axis).collect();
        assert_eq!(
            axes,
            [
                ScrollAxis::Horizontal,
                ScrollAxis::Vertical,
                ScrollAxis::Both
            ]
        );
        for (_, c) in &a {
            assert!(r.shrink(ARROW_RADIUS).contains(*c), "{c:?} inside {r:?}");
        }
        // At the right edge's middle, the bottom edge's middle, the corner.
        assert!((a[0].1.y - r.center().y).abs() < 0.5 && a[0].1.x > r.center().x);
        assert!((a[1].1.x - r.center().x).abs() < 0.5 && a[1].1.y > r.center().y);
        assert!(a[2].1.x == a[0].1.x && a[2].1.y == a[1].1.y);
        // A small window gets none.
        let small = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(150.0, 400.0));
        assert!(scroll_arrows(small).is_empty());
    }

    /// The overlay over a made-up desktop with one window.
    struct OverlayRig {
        shot: Option<peekture_capture::DesktopShot>,
        overlay: Option<super::Overlay>,
        full: egui::Rect,
        scroll: Option<(super::ScrollAxis, PxRect, Option<String>)>,
    }

    const WINDOW: PxRect = PxRect {
        x: 100,
        y: 100,
        width: 800,
        height: 500,
    };

    fn overlay_rig() -> egui_kittest::Harness<'static, OverlayRig> {
        use peekture_capture::{DesktopShot, MonitorInfo, WindowInfo};
        let bounds = PxRect {
            x: 0,
            y: 0,
            width: 1200,
            height: 800,
        };
        let shot = DesktopShot {
            image: image::RgbaImage::from_pixel(1200, 800, image::Rgba([200, 200, 200, 255])),
            bounds,
            monitors: vec![MonitorInfo {
                name: "Screen".into(),
                rect: bounds,
                scale: 1.0,
                primary: true,
            }],
            windows: vec![WindowInfo {
                title: "Notes".into(),
                app: "notes".into(),
                rect: WINDOW,
            }],
            cursor: None,
            per_unit: 1.0,
        };
        let rig = OverlayRig {
            shot: Some(shot),
            overlay: None,
            full: egui::Rect::NOTHING,
            scroll: None,
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(
                |ui, rig: &mut OverlayRig| {
                    if let Some(shot) = rig.shot.take() {
                        let mut ov = super::Overlay::new(ui.ctx(), shot, false, false);
                        ov.scroll_arrows = true;
                        rig.overlay = Some(ov);
                    }
                    rig.full = ui.max_rect();
                    let outcome = rig.overlay.as_mut().and_then(|ov| ov.ui(ui));
                    if let Some(super::OverlayOutcome::Scroll { rect, source, axis }) = outcome {
                        rig.scroll = Some((axis, rect, source));
                    }
                },
                rig,
            );
        h.run();
        h
    }

    /// Where an arrow of [`WINDOW`] is on screen.
    fn arrow_at(
        h: &egui_kittest::Harness<'static, OverlayRig>,
        axis: super::ScrollAxis,
    ) -> egui::Pos2 {
        let full = h.state().full;
        let (sx, sy) = (full.width() / 1200.0, full.height() / 800.0);
        let r = egui::Rect::from_min_size(
            full.min + egui::vec2(WINDOW.x as f32 * sx, WINDOW.y as f32 * sy),
            egui::vec2(WINDOW.width as f32 * sx, WINDOW.height as f32 * sy),
        );
        super::scroll_arrows(r)
            .into_iter()
            .find(|(a, _)| *a == axis)
            .map(|(_, c)| c)
            .unwrap_or(egui::Pos2::ZERO)
    }

    fn click(h: &mut egui_kittest::Harness<'static, OverlayRig>, at: egui::Pos2) {
        h.hover_at(at);
        h.run();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
    }

    #[test]
    fn a_click_on_a_scroll_arrow_scrolls_the_window_under_it() {
        use super::ScrollAxis;
        for axis in [
            ScrollAxis::Horizontal,
            ScrollAxis::Vertical,
            ScrollAxis::Both,
        ] {
            let mut h = overlay_rig();
            let at = arrow_at(&h, axis);
            click(&mut h, at);
            assert_eq!(
                h.state().scroll,
                Some((axis, WINDOW, Some("Notes".to_owned()))),
                "{axis:?}"
            );
        }
        // Elsewhere in the window a click is not a scrolling capture.
        let mut h = overlay_rig();
        click(&mut h, egui::pos2(300.0, 300.0));
        assert_eq!(h.state().scroll, None);
    }

    /// The Capture program's window, and the heights it asked for.
    struct WindowRig {
        capture: super::CaptureController,
        settings: crate::settings::Settings,
        heights: Vec<f32>,
    }

    fn window_rig() -> egui_kittest::Harness<'static, WindowRig> {
        let rig = WindowRig {
            capture: super::CaptureController {
                root_is_window: true,
                window_open: true,
                ..super::CaptureController::default()
            },
            settings: crate::settings::Settings::default(),
            heights: Vec::new(),
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(super::WINDOW_SIZE_NO_PRESETS)
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(200)
            .build_ui_state(
                |ui, rig: &mut WindowRig| {
                    let _ = rig.capture.window_ui(ui, &mut rig.settings);
                    let asked: Vec<f32> = ui.ctx().viewport(|v| {
                        v.commands
                            .iter()
                            .filter_map(|c| match c {
                                egui::ViewportCommand::InnerSize(s) => Some(s.y),
                                _ => None,
                            })
                            .collect()
                    });
                    rig.heights.extend(asked);
                },
                rig,
            );
        h.run();
        h
    }

    fn click_at<T>(h: &mut egui_kittest::Harness<'_, T>, at: egui::Pos2) {
        h.hover_at(at);
        h.run();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
    }

    /// The window is low and a list cannot leave it: a list scrolls rather
    /// than cover its own field, and what works today shows without that.
    #[test]
    fn the_lists_open_clear_of_their_fields_in_the_real_window() {
        use egui::accesskit::Role;
        let mut h = window_rig();
        // All-in-One picks the selection as you go: its list stays shut.
        let fields = |h: &egui_kittest::Harness<'_, WindowRig>| -> Vec<egui::Rect> {
            h.query_all_by_role(Role::ComboBox)
                .map(|n| n.rect())
                .collect()
        };
        let all_in_one = fields(&h);
        click_at(&mut h, all_in_one[0].center());
        assert!(h.query_by_label("Region").is_none());

        h.state_mut().settings.capture.mode = super::CaptureMode::Region;
        h.run();
        let image = fields(&h);
        assert_eq!(image.len(), 3);
        let modes = [
            "Region",
            "Window",
            "Fullscreen",
            "Scrolling",
            "Panoramic",
            "Grab Text",
        ];
        let shares = ["None", "Clipboard", "File"];
        for (i, rows) in [(0, &modes[..]), (1, &["None"][..]), (2, &shares[..])] {
            let field = image[i];
            click_at(&mut h, field.center());
            let mut top = field.bottom();
            for name in rows {
                let row = h.get_by_role_and_label(Role::Button, name).rect();
                let gap = row.top() - top;
                assert!((0.0..=6.0).contains(&gap), "{name}: {row} under {top}");
                top = row.bottom();
            }
            assert!(top <= super::WINDOW_SIZE_NO_PRESETS.y, "{top}");
            h.key_press(egui::Key::Escape);
            h.run();
        }
    }

    #[test]
    fn presets_are_hidden_at_first_and_open_like_a_drawer() {
        use super::{WINDOW_SIZE_NO_PRESETS, open_height};
        let mut h = window_rig();
        assert!(h.query_by_label("Region to Clipboard").is_none());
        assert!(h.state().heights.is_empty(), "{:?}", h.state().heights);
        // Open: the window grows over several frames, then the presets slide
        // down from under the Presets bar.
        h.get_by_label("Presets").click();
        let bar = h.get_by_label("Presets").rect().bottom();
        let (mut rows_while_growing, mut tops) = (false, Vec::new());
        for _ in 0..60 {
            h.step();
            let c = &h.state().capture;
            rows_while_growing |= c.height_open < 1.0 && c.drawer_open > 0.0;
            if c.height_open >= 1.0
                && let Some(row) = h.query_by_label("Region to Clipboard")
            {
                tops.push(row.rect().top());
            }
        }
        let grow = std::mem::take(&mut h.state_mut().heights);
        assert!(grow.len() >= 6, "smooth, not a jump: {grow:?}");
        assert!(grow.windows(2).all(|w| w[0] < w[1]), "{grow:?}");
        assert_eq!(grow.last(), Some(&open_height(6)));
        assert!(!rows_while_growing, "the window first, then the presets");
        assert!(tops.windows(2).all(|w| w[0] <= w[1]), "{tops:?}");
        let (first, last) = (tops[0], tops[tops.len() - 1]);
        assert!(
            first < bar && bar < last,
            "from under the bar: {tops:?}, bar {bar}"
        );
        // Close: the presets slide back up, then the window shrinks smoothly.
        h.get_by_label("Presets").click();
        let mut shrinking_with_rows = false;
        for _ in 0..60 {
            h.step();
            let s = h.state();
            shrinking_with_rows |= !s.heights.is_empty() && s.capture.drawer_open > 0.0;
        }
        let shrink = std::mem::take(&mut h.state_mut().heights);
        assert!(shrink.len() >= 6, "{shrink:?}");
        assert!(shrink.windows(2).all(|w| w[0] > w[1]), "{shrink:?}");
        assert_eq!(shrink.last(), Some(&WINDOW_SIZE_NO_PRESETS.y));
        assert!(!shrinking_with_rows, "the presets first, then the window");
        assert!(h.query_by_label("Region to Clipboard").is_none());
    }

    /// The window opens tall enough for every preset (the last of the six
    /// default ones was cut off).
    #[test]
    fn the_open_drawer_shows_every_preset() {
        let mut h = window_rig();
        h.get_by_label("Presets").click();
        h.run();
        let bottom = h.ctx.content_rect().bottom();
        let presets = crate::settings::Settings::default().presets;
        assert_eq!(presets.len(), 6);
        for p in &presets {
            let row = h.get_by_label(&p.name).rect();
            assert!(
                row.bottom() <= bottom,
                "{}: {row:?}, window bottom {bottom}",
                p.name
            );
        }
        // Not much more: the last one ends near the window's bottom.
        let last = h.get_by_label(&presets[5].name).rect();
        assert!(
            bottom - last.bottom() < super::PRESET_ROW,
            "{last:?}, {bottom}"
        );
    }

    /// A controller whose cloak calls go to `log` ("cloak" / "uncloak").
    fn cloaking(log: &std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> super::CaptureController {
        let log = log.clone();
        super::CaptureController {
            root_is_window: true,
            cloak: Some(Box::new(move |cloaked| {
                let call = if cloaked { "cloak" } else { "uncloak" };
                log.lock().unwrap().push(call.into());
                true
            })),
            ..super::CaptureController::default()
        }
    }

    /// The root window shows at a new shape (here the region picker's) only
    /// once frames have been drawn at it: cloaked until then. Shown at once,
    /// the screen showed it for a few frames before anything was drawn at
    /// that shape, a white or black flash before the region picker.
    #[test]
    fn the_window_shows_at_a_new_shape_only_once_drawn() {
        use std::sync::{Arc, Mutex};
        struct Rig {
            capture: super::CaptureController,
            reshape: bool,
            log: Arc<Mutex<Vec<String>>>,
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let rig = Rig {
            capture: cloaking(&log),
            reshape: false,
            log: log.clone(),
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(400.0, 300.0))
            .build_ui_state(
                |ui, rig: &mut Rig| {
                    let ctx = ui.ctx().clone();
                    let _ = rig.capture.logic(&ctx);
                    if std::mem::take(&mut rig.reshape) {
                        rig.capture
                            .reshape(&ctx, (0, 0), egui::vec2(800.0, 600.0), 1.0);
                    }
                    let shown = ctx.viewport(|v| {
                        v.commands
                            .iter()
                            .any(|c| matches!(c, egui::ViewportCommand::Visible(true)))
                    });
                    let size = ctx.content_rect().size();
                    let mut log = rig.log.lock().unwrap();
                    if shown {
                        log.push("show".into());
                    }
                    log.push(format!("drawn {}x{}", size.x, size.y));
                },
                rig,
            );
        h.run();
        log.lock().unwrap().clear();
        h.state_mut().reshape = true;
        for _ in 0..8 {
            h.step();
        }
        let log = log.lock().unwrap().clone();
        let at = |call: &str| log.iter().position(|e| e == call);
        let (cloak, show, uncloak) = (at("cloak"), at("show"), at("uncloak"));
        assert!(
            cloak.is_some() && cloak < show,
            "cloaked before shown: {log:?}"
        );
        let (show, uncloak) = (show.unwrap(), uncloak.expect("shown in the end"));
        let drawn = log[show..uncloak]
            .iter()
            .filter(|e| *e == "drawn 800x600")
            .count();
        assert!(drawn >= 2, "drawn at the new shape first: {log:?}");
        assert_eq!(log.iter().filter(|e| *e == "uncloak").count(), 1);
    }

    /// A cloaked window that draws nothing (hidden again meanwhile) does not
    /// stay cloaked: shown later, it would be invisible.
    #[test]
    fn a_cloaked_window_that_draws_nothing_is_uncloaked_after_a_while() {
        use std::sync::{Arc, Mutex};
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut c = cloaking(&log);
        let ctx = egui::Context::default();
        c.show_root(&ctx);
        let input = |t: f64| egui::RawInput {
            time: Some(t),
            ..Default::default()
        };
        let _ = ctx.run_logic(&input(0.2), |ctx| {
            let _ = c.logic(ctx);
        });
        assert_eq!(*log.lock().unwrap(), ["cloak"]);
        std::thread::sleep(super::CLOAK_WAIT + std::time::Duration::from_millis(50));
        let _ = ctx.run_logic(&input(0.2), |ctx| {
            let _ = c.logic(ctx);
        });
        assert_eq!(*log.lock().unwrap(), ["cloak", "uncloak"]);
    }

    #[test]
    fn all_in_one_waits_3_seconds_and_image_has_time_delay() {
        use crate::settings::CaptureMode;
        let mut h = window_rig();
        assert_eq!(h.state().settings.capture.mode, CaptureMode::AllInOne);
        assert!(h.query_by_label("Time Delay").is_none());
        // The switch sits after its label, in the same row.
        let label = h.get_by_label("3 Second Delay").rect();
        click_at(&mut h, egui::pos2(label.right() + 19.0, label.center().y));
        assert_eq!(h.state().settings.capture.delay_secs, 3);
        // Image has Time Delay (5 s until set otherwise), not the fixed one.
        h.get_by_label("Image").click();
        h.run();
        assert!(h.query_by_label("3 Second Delay").is_none());
        assert!(h.query_by_label("Time Delay").is_some());
        assert_eq!(h.state().settings.capture.delay_secs, super::DEFAULT_DELAY);
        // Back in All-in-One the delay is 3 s again.
        h.get_by_label("All-in-One").click();
        h.run();
        assert_eq!(h.state().settings.capture.delay_secs, 3);
    }

    /// The countdown's Skip captures at once, its Cancel does not capture.
    #[test]
    fn the_countdown_can_be_skipped() {
        for (label, captures) in [("Skip", true), ("Cancel", false)] {
            let capture = super::CaptureController {
                state: super::State::Countdown {
                    until: std::time::Instant::now() + std::time::Duration::from_secs(600),
                },
                ..super::CaptureController::default()
            };
            let mut h = egui_kittest::Harness::builder()
                // The rig keeps 8 points free around it.
                .with_size(super::COUNTDOWN_SIZE + egui::Vec2::splat(16.0))
                .build_ui_state(
                    |ui, c: &mut super::CaptureController| {
                        if c.overlay_active() {
                            let _ = c.overlay_ui(ui);
                        }
                    },
                    capture,
                );
            h.step();
            let all = egui::Rect::from_min_size(egui::pos2(8.0, 8.0), super::COUNTDOWN_SIZE);
            for b in ["Skip", "Cancel"] {
                assert!(
                    all.contains_rect(h.get_by_label(b).rect()),
                    "{b} is cut off"
                );
            }
            h.get_by_label(label).click();
            h.step();
            h.step();
            let waiting = matches!(h.state().state, super::State::Waiting { .. });
            assert_eq!(waiting, captures, "{label}");
            assert_eq!(h.state().is_busy(), captures, "{label}");
        }
    }

    /// Two screens beside each other, as they are captured.
    fn two_screens(count: i32) -> peekture_capture::DesktopShot {
        let rect = |x, width| PxRect {
            x,
            y: 0,
            width,
            height: 300,
        };
        let monitor = |x: i32| peekture_capture::MonitorInfo {
            name: format!("Screen {}", x / 400 + 1),
            rect: rect(x, 400),
            scale: 1.0,
            primary: x == 0,
        };
        let all = rect(0, 400 * count as u32);
        peekture_capture::DesktopShot {
            image: image::RgbaImage::new(all.width, all.height),
            bounds: all,
            monitors: (0..count).map(|n| monitor(400 * n)).collect(),
            windows: Vec::new(),
            cursor: Some((5, 5)),
            per_unit: 1.0,
        }
    }

    /// It took the one with the pointer, which is where the Capture Window
    /// is. A drag takes the screen too, not a part of it.
    #[test]
    fn a_fullscreen_capture_asks_which_of_two_screens() {
        type Rig = (super::CaptureController, Option<super::Captured>);
        let rig = |count| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(Ok(two_screens(count))).unwrap();
            let now = std::time::Instant::now();
            let mut c = super::CaptureController {
                state: super::State::Waiting {
                    until: now,
                    started: now,
                    rx: Some(rx),
                },
                ..super::CaptureController::default()
            };
            c.options.mode = super::CaptureMode::Fullscreen;
            egui_kittest::Harness::builder()
                .with_size(egui::vec2(800.0, 300.0))
                .build_ui_state(
                    |ui, (c, taken): &mut Rig| {
                        let ctx = ui.ctx().clone();
                        let now = c.logic_grab(&ctx);
                        *taken = taken.take().or(now).or_else(|| c.overlay_ui(ui));
                    },
                    (c, None),
                )
        };
        let source = |h: &egui_kittest::Harness<'_, Rig>| {
            let taken = h.state().1.as_ref()?;
            assert_eq!(taken.image.dimensions(), (400, 300));
            taken.source.clone()
        };
        let mut one = rig(1);
        one.step();
        assert_eq!(source(&one).as_deref(), Some("Screen 1"));

        // The left button only.
        let (left, right) = (egui::PointerButton::Primary, egui::PointerButton::Secondary);
        for (with, from, to) in [
            (left, 600.0, 600.0),
            (left, 500.0, 700.0),
            (right, 500.0, 700.0),
        ] {
            let mut two = rig(2);
            two.step();
            assert_eq!(source(&two), None);
            let button = |x, pressed| egui::Event::PointerButton {
                pos: egui::pos2(x, 100.0),
                button: with,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            two.hover_at(egui::pos2(from, 100.0));
            two.step();
            two.event(button(from, true));
            two.step();
            two.hover_at(egui::pos2(to, 100.0));
            two.step();
            two.event(button(to, false));
            two.step();
            let wanted = (with == left).then_some("Screen 2");
            assert_eq!(source(&two).as_deref(), wanted);
        }
    }

    /// Windows took a press on the top row for one on a title bar: it moved
    /// the picker instead of selecting.
    #[test]
    fn the_picker_covers_the_first_and_the_last_row() {
        let ctx = egui::Context::default();
        let (mut at, mut size) = (None, None);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            super::CaptureController::default().become_overlay(ui.ctx(), &two_screens(2));
            ui.ctx().viewport(|v| {
                for c in &v.commands {
                    match c {
                        egui::ViewportCommand::OuterPosition(p) => at = Some(*p),
                        egui::ViewportCommand::InnerSize(s) => size = Some(*s),
                        _ => {}
                    }
                }
            });
        });
        out.textures_delta.clear();
        // A row more at the top, for Windows to take, and the content one down.
        let row = if cfg!(windows) { 1.0 } else { 0.0 };
        assert_eq!(at, Some(egui::pos2(0.0, -row)));
        assert_eq!(size, Some(egui::vec2(800.0, 300.0 + row)));
        // The picture has its own size in it, at any scale.
        for scale in [1.0, 1.25, 1.5] {
            let content = egui::Rect::from_min_size(egui::Pos2::ZERO, size.unwrap() / scale);
            let shown = super::on_screen(content, scale).size() * scale;
            assert!(
                (shown - egui::vec2(800.0, 300.0)).length() < 0.01,
                "{shown}"
            );
        }
    }

    #[test]
    fn key_names_get_spaces() {
        assert_eq!(key_name("PrintScreen"), "Print Screen");
        assert_eq!(key_name("Ctrl+Shift+C"), "Ctrl+Shift+C");
        assert_eq!(key_name("F12"), "F12");
    }
}
