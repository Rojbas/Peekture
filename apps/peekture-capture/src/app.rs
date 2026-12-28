//! The Capture program's window: the Capture Window when shown, the capture
//! flow's overlay while capturing, hidden otherwise.

use eframe::egui::{self, Context, ViewportCommand};
use peekture_capture_ui::capture::{CaptureController, Captured};
use peekture_ui_common::inbox::{self, Inbox};
use peekture_ui_common::instance::{self, EDITOR, EDITOR_EXE, Request};
use peekture_ui_common::settings::Owner;
use peekture_ui_common::{CaptureMode, Paths, Settings, theme};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

/// The window title; starts with the capture flow's `TITLE_PREFIX`, so window
/// capture never offers our own window.
pub const TITLE: &str = "Peekture Capture";

/// What the tray, the hotkeys and the Editor ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A capture, in this mode or with the Capture Window's options.
    Capture(Option<CaptureMode>),
    ShowWindow,
    OpenEditor,
    Quit,
    /// For an update, so not in the middle of a capture; or not after all.
    QuitWhenIdle(bool),
}

/// The Capture Window's size on first show.
pub fn initial_size() -> egui::Vec2 {
    CaptureController::default().window_size()
}

/// A message box, off the UI thread so the tray and hotkeys keep working.
pub fn message(text: &str) {
    let text = text.to_owned();
    std::thread::spawn(move || message_and_wait(&text));
}

/// A message box; returns once it is closed. For a program about to end, which
/// would take one of [`message`] with it.
pub fn message_and_wait(text: &str) {
    log::warn!("{text}");
    let _ = rfd::MessageDialog::new()
        .set_title("Peekture Capture")
        .set_description(text)
        .set_level(rfd::MessageLevel::Warning)
        .show();
}

pub struct CaptureApp {
    paths: Paths,
    settings: Settings,
    capture: CaptureController,
    events: Receiver<Event>,
    inbox: Inbox,
    applied_dark: Option<bool>,
    quitting: bool,
    /// End as soon as no capture is going on.
    quit_when_idle: bool,
    /// Whether the tray icon is to be seen. Without it closing the Capture
    /// Window ends the program: hidden, it could not be ended
    /// (`without_a_tray_icon_closing_the_window_ends_the_program`).
    pub tray_shown: Box<dyn Fn() -> bool>,
    /// Our part of the settings as last written ([`Owner::Capture`]).
    saved: String,
    checked: Instant,
    /// The settings file's time when we last read the Editor's part.
    seen: Option<SystemTime>,
    /// No frame drawn yet. eframe creates the window hidden and shows it
    /// after its first painted frame, also when it should stay hidden (it
    /// paints hidden windows too): the first frame hides it again.
    first_frame: bool,
    /// The window, when its swap chain is kept as tall as the open presets
    /// drawer ([`peekture_capture::keep_surface_tall`]).
    tall_surface: Option<isize>,
    /// Frames in a row egui laid the window out taller than it is.
    laid_out_taller: u32,
}

impl CaptureApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        paths: Paths,
        settings: Settings,
        events: Receiver<Event>,
        show: bool,
        notice: Option<String>,
    ) -> Self {
        theme::install_system_font(&cc.egui_ctx);
        let mut capture = CaptureController::default();
        capture.root_is_window = true;
        // A composition swap chain is cut off at the window's edge, not
        // stretched to it: kept as tall as the open presets drawer, the
        // growing Capture Window uncovers what is already drawn there instead
        // of black (measured on screen, frame by frame).
        let hwnd = own_hwnd(cc);
        let tall_surface = hwnd.filter(|_| composition_swap_chain(cc));
        // Shown at a new shape only once drawn at it (`CaptureController::show_root`).
        if let Some(hwnd) = hwnd {
            capture.cloak = Some(Box::new(move |cloaked| {
                peekture_capture::set_cloaked(hwnd, cloaked)
            }));
        }
        capture.window_open = show;
        capture.notice = notice;
        Self {
            inbox: Inbox::new(paths.inbox_dir()),
            saved: owned_json(&settings),
            seen: modified(&paths),
            paths,
            settings,
            capture,
            events,
            applied_dark: None,
            quitting: false,
            quit_when_idle: false,
            tray_shown: Box::new(|| true),
            checked: Instant::now(),
            first_frame: true,
            tall_surface,
            laid_out_taller: 0,
        }
    }

    fn start(&mut self, ctx: &Context, mode: Option<CaptureMode>) {
        let mut o = self.settings.capture;
        if let Some(m) = mode {
            o.mode = m;
            o.delay_secs = 0;
        }
        self.capture.start(ctx, o);
    }

    fn show_window(&mut self, ctx: &Context) {
        if self.capture.is_busy() {
            return;
        }
        let was_open = std::mem::replace(&mut self.capture.window_open, true);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(self.capture.window_size()));
        if was_open {
            // On the screen already: cloaked, it would blink.
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        } else {
            self.capture.show_root(ctx);
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn hide_window(&mut self, ctx: &Context) {
        self.capture.window_open = false;
        self.capture.hide_root(ctx);
    }

    /// Keep the capture, then hand it to the Editor: tell a running one, start
    /// one when the capture should show, otherwise leave it for the Editor's
    /// next start.
    fn on_captured(&mut self, c: Captured) {
        let wants_editor = match self.keep(c, copy_image) {
            Ok(meta) => meta.wants_editor(),
            Err(e) => {
                message(&format!("The capture could not be saved: {e}"));
                return;
            }
        };
        let root = self.paths.root.clone();
        // Off the UI thread: reaching the Editor may take a moment.
        std::thread::spawn(move || hand_to_editor(&root, wants_editor));
    }

    /// Put the capture in the inbox, then `copy` it if asked: a copy there is
    /// no memory for ends the program, and the capture was lost with it. It is
    /// copied before the Editor is told, so it is on the clipboard when the
    /// Editor comes forward; also when it could not be saved.
    fn keep(
        &mut self,
        c: Captured,
        copy: impl FnOnce(&image::RgbaImage),
    ) -> std::io::Result<inbox::Meta> {
        let meta = inbox::Meta::of(&c.options, c.source);
        let kept = self.inbox.put(&c.image, &meta);
        if kept.is_err() {
            // It says that the capture is kept.
            self.capture.notice = None;
        }
        if meta.copies_image(&c.options) {
            copy(&c.image);
        }
        kept.map(|_| meta)
    }

    fn poll_events(&mut self, ctx: &Context) {
        let mut events: Vec<Event> = self.events.try_iter().collect();
        if std::mem::take(&mut self.capture.open_editor) {
            events.push(Event::OpenEditor);
        }
        for e in events {
            match e {
                Event::Capture(mode) => self.start(ctx, mode),
                Event::ShowWindow => self.show_window(ctx),
                Event::OpenEditor => {
                    let root = self.paths.root.clone();
                    std::thread::spawn(move || {
                        let open = Request::Open(Vec::new());
                        if let Err(e) =
                            instance::ask_or_launch(&root, EDITOR, &open, EDITOR_EXE, &[])
                        {
                            message(&e);
                        }
                    });
                }
                Event::Quit => self.quit(ctx),
                Event::QuitWhenIdle(quit) => self.quit_when_idle = quit,
            }
        }
    }

    fn quit(&mut self, ctx: &Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Write our settings when they changed; take the Editor's (theme, …)
    /// when the file changed under us.
    /// Once a second, and as the program ends.
    fn sync_settings(&mut self) {
        if !self.quitting && self.checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.checked = Instant::now();
        let now = owned_json(&self.settings);
        if now != self.saved {
            self.settings.save_as(&self.paths, Owner::Capture);
            self.saved = now;
            self.seen = modified(&self.paths);
        } else if modified(&self.paths) != self.seen {
            self.settings.take_others(&self.paths, Owner::Capture);
            self.seen = modified(&self.paths);
        }
    }
}

impl eframe::App for CaptureApp {
    /// The Capture Window's background: what shows below its content in the
    /// swap chain kept taller than the window, as the window grows.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        let pal = if visuals.dark_mode {
            theme::Palette::DARK
        } else {
            theme::Palette::LIGHT
        };
        pal.capture_bg.to_normalized_gamma_f32()
    }

    /// Runs every frame, also while the window is hidden.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        if let Some(c) = self.capture.logic(ctx) {
            self.on_captured(c);
        }
        if let Some(e) = self.capture.error.take() {
            message(&format!("Capture failed: {e}"));
        }
        if let Some(n) = self.capture.notice.take() {
            message(&n);
        }
        if self.quit_when_idle && !self.capture.is_busy() {
            self.quit_when_idle = false;
            self.quit(ctx);
        }
        // Closing the Capture Window hides it; the program keeps running in
        // the tray until Exit.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.capture.is_busy() {
                // Alt+F4 on the region picker, the countdown or the panel.
                // Only hidden, the capture went on unseen and no other could
                // start (`closing_the_region_picker_ends_the_capture`).
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.capture.cancel(ctx);
            } else if (self.tray_shown)() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide_window(ctx);
            } else {
                self.quitting = true;
            }
        }
        self.sync_settings();
        // Settings changes from the Editor, tray clicks while idle.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        // Hidden at start stays hidden: shown, the closed Capture Window was
        // an empty black window (`the_window_stays_hidden_after_the_first_frame`).
        if std::mem::take(&mut self.first_frame)
            && !self.capture.window_open
            && !self.capture.overlay_active()
        {
            self.capture.hide_at_start(&ctx);
        }
        if let Some(hwnd) = self.tall_surface {
            // Only the swap chain is taller than the window: egui lays out at
            // the window's own size. Should a library update change that, the
            // window would be cut off; then it goes without the tall swap
            // chain (`the_tall_swap_chain_was_checked_on_screen_with_these_libraries`).
            let ppp = ctx.pixels_per_point();
            let laid_out = (ctx.content_rect().height() * ppp).round() as u32;
            let taller = peekture_capture::client_height(hwnd).is_some_and(|h| laid_out > h + 1);
            self.laid_out_taller = if taller { self.laid_out_taller + 1 } else { 0 };
            if self.laid_out_taller >= 3 {
                log::warn!(
                    "egui lays the Capture Window out taller than it is: its swap chain is no longer kept tall"
                );
                let _ = peekture_capture::keep_surface_tall(hwnd, 0);
                self.tall_surface = None;
            } else if !peekture_capture::keep_surface_tall(
                hwnd,
                (CaptureController::OPEN_HEIGHT * ppp).round() as u32,
            ) {
                log::warn!("the Capture Window's swap chain cannot be kept tall");
                self.tall_surface = None;
            }
        }
        let dark = self.settings.theme.is_dark(&ctx);
        if self.applied_dark != Some(dark) {
            theme::apply(&ctx, dark);
            self.applied_dark = Some(dark);
        }
        if self.capture.overlay_active() {
            if let Some(c) = self.capture.overlay_ui(root) {
                self.on_captured(c);
            }
            return;
        }
        if !self.capture.window_open {
            return;
        }
        if let Some(o) = self.capture.window_ui(root, &mut self.settings) {
            self.capture.start(&ctx, o);
        }
    }
}

/// The app with what must live as long as it: the tray icon and the hotkeys.
pub struct WithTray {
    pub app: CaptureApp,
    pub _tray: Option<tray_icon::TrayIcon>,
    pub _hotkeys: Option<global_hotkey::GlobalHotKeyManager>,
}

impl eframe::App for WithTray {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.app.clear_color(visuals)
    }

    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
    }
}

/// Whether this window draws through a Direct3D 12 composition swap chain
/// (DirectComposition; see `wgpu_config`).
fn composition_swap_chain(cc: &eframe::CreationContext<'_>) -> bool {
    use eframe::egui_wgpu::wgpu;
    cc.wgpu_render_state
        .as_ref()
        .is_some_and(|r| r.adapter.get_info().backend == wgpu::Backend::Dx12)
        && crate::dx12_presentation() == wgpu::Dx12SwapchainKind::DxgiFromVisual
}

/// This window's `HWND`.
fn own_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        _ => None,
    }
}

/// Tell the Editor a capture waits in the inbox, starting it if it should
/// show the capture and is not running.
fn hand_to_editor(root: &std::path::Path, wants_editor: bool) {
    let result = if instance::is_running(root, EDITOR) {
        instance::hand_over(root, EDITOR, &Request::Captured).map_err(|e| e.to_string())
    } else if wants_editor {
        instance::launch(EDITOR_EXE, &["--take-captures"])
            .map_err(|e| format!("could not start the Editor: {e}"))
    } else {
        // Copied or kept quietly: the Editor takes it at its next start.
        Ok(())
    };
    if let Err(e) = result {
        message(&format!(
            "The capture is safe in {}, but the Editor could not take it: {e}",
            root.join("inbox").display()
        ));
    }
}

/// Our part of the settings, to notice changes.
fn owned_json(s: &Settings) -> String {
    let Ok(serde_json::Value::Object(all)) = serde_json::to_value(s) else {
        return String::new();
    };
    let mine: serde_json::Map<_, _> = all
        .into_iter()
        .filter(|(k, _)| Owner::Capture.owns(k))
        .collect();
    serde_json::Value::Object(mine).to_string()
}

fn modified(paths: &Paths) -> Option<SystemTime> {
    std::fs::metadata(paths.settings_file())
        .and_then(|m| m.modified())
        .ok()
}

fn copy_image(img: &image::RgbaImage) {
    let res = arboard::Clipboard::new().and_then(|mut c| {
        c.set_image(arboard::ImageData {
            width: img.width() as usize,
            height: img.height() as usize,
            bytes: std::borrow::Cow::Borrowed(img.as_raw()),
        })
    });
    if let Err(e) = res {
        message(&format!("Copying the capture to the clipboard failed: {e}"));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The Capture program, and the window's Visible commands of each frame.
    struct Recorder {
        app: CaptureApp,
        frames: Vec<Vec<bool>>,
    }

    impl eframe::App for Recorder {
        fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
            self.app.logic(ctx, frame);
        }

        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            self.app.ui(ui, frame);
            let visible = ui.ctx().viewport(|v| {
                v.commands
                    .iter()
                    .filter_map(|c| match c {
                        ViewportCommand::Visible(v) => Some(*v),
                        _ => None,
                    })
                    .collect()
            });
            self.frames.push(visible);
        }
    }

    /// The Capture program on a fresh data folder, its window shown at start or not.
    fn run(tag: &str, show: bool) -> Vec<Vec<bool>> {
        let root =
            std::env::temp_dir().join(format!("peekture-capture-app-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let paths = Paths {
            root: root.clone(),
            portable: true,
        };
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(730.0, 350.0))
            .build_eframe(move |cc| Recorder {
                app: CaptureApp::new(cc, paths, Settings::default(), rx, show, None),
                frames: Vec::new(),
            });
        h.run();
        let frames = std::mem::take(&mut h.state_mut().frames);
        drop(h);
        let _ = std::fs::remove_dir_all(&root);
        frames
    }

    /// eframe shows the window after its first frame and hides it only then:
    /// it flashed as the Editor's Capture button started the program.
    #[test]
    fn a_window_that_starts_hidden_is_cloaked_until_it_is() {
        use std::sync::{Arc, Mutex};
        let root =
            std::env::temp_dir().join(format!("peekture-capture-app-cloak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for show in [false, true] {
            let paths = Paths {
                root: root.clone(),
                portable: true,
            };
            let log = Arc::new(Mutex::new(Vec::new()));
            let calls = log.clone();
            let (_tx, rx) = std::sync::mpsc::channel();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(730.0, 350.0))
                .build_eframe(move |cc| {
                    let ctx = cc.egui_ctx.clone();
                    let mut app = CaptureApp::new(cc, paths, Settings::default(), rx, show, None);
                    app.capture.cloak = Some(Box::new(move |cloaked| {
                        let frame = ctx.cumulative_pass_nr();
                        calls.lock().unwrap().push((cloaked, frame));
                        true
                    }));
                    Recorder {
                        app,
                        frames: Vec::new(),
                    }
                });
            for _ in 0..8 {
                h.step();
            }
            let log = log.lock().unwrap().clone();
            if show {
                assert!(log.is_empty(), "{log:?}");
                continue;
            }
            // In the first frame, and back in a later one.
            assert_eq!(log.first(), Some(&(true, 0)));
            assert!(matches!(log[1..], [(false, frame)] if frame > 0), "{log:?}");
            assert_eq!(h.state().frames.first(), Some(&vec![false]));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Some Linux desktops show no tray icons, and Exit is in its menu only.
    #[test]
    fn without_a_tray_icon_closing_the_window_ends_the_program() {
        let root =
            std::env::temp_dir().join(format!("peekture-capture-app-tray-{}", std::process::id()));
        for tray in [true, false] {
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let paths = Paths {
                root: root.clone(),
                portable: true,
            };
            let (_tx, rx) = std::sync::mpsc::channel();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(730.0, 350.0))
                .build_eframe(move |cc| {
                    let mut app = CaptureApp::new(cc, paths, Settings::default(), rx, true, None);
                    app.tray_shown = Box::new(move || tray);
                    Recorder {
                        app,
                        frames: Vec::new(),
                    }
                });
            h.step();
            let input = h.input_mut();
            let window = input.viewports.entry(input.viewport_id).or_default();
            window.events.push(egui::ViewportEvent::Close);
            h.state_mut().app.settings.presets_version = 7;
            h.state_mut().app.checked = Instant::now() + Duration::from_secs(60);
            h.step();
            let app = &h.state().app;
            assert_eq!(app.quitting, !tray);
            assert_eq!(app.capture.window_open, !tray, "only hidden");
            let saved = Settings::load(&app.paths).presets_version;
            assert_eq!(saved == 7, !tray, "an option changed just before");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Alt+F4 on the countdown or the region picker only hid it: the capture
    /// went on unseen, and no other could start.
    #[test]
    fn closing_the_region_picker_ends_the_capture() {
        let root =
            std::env::temp_dir().join(format!("peekture-capture-app-alt-{}", std::process::id()));
        for (was_open, tray) in [(true, true), (false, true), (false, false)] {
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let paths = Paths {
                root: root.clone(),
                portable: true,
            };
            let (_tx, rx) = std::sync::mpsc::channel();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(730.0, 350.0))
                .build_eframe(move |cc| {
                    let mut app =
                        CaptureApp::new(cc, paths, Settings::default(), rx, was_open, None);
                    app.tray_shown = Box::new(move || tray);
                    Recorder {
                        app,
                        frames: Vec::new(),
                    }
                });
            h.step();
            let ctx = h.ctx.clone();
            let waits = peekture_ui_common::settings::CaptureOptions {
                delay_secs: 600,
                ..Default::default()
            };
            h.state_mut().app.capture.start(&ctx, waits);
            assert!(h.state().app.capture.overlay_active());
            let input = h.input_mut();
            let window = input.viewports.entry(input.viewport_id).or_default();
            window.events.push(egui::ViewportEvent::Close);
            h.step();
            let app = &h.state().app;
            assert!(!app.capture.is_busy(), "it goes on unseen");
            assert!(!app.quitting, "only the capture ends");
            assert_eq!(app.capture.window_open, was_open, "as before the capture");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Another program asks for it, for an update.
    #[test]
    fn an_update_waits_for_the_capture_to_end() {
        let root =
            std::env::temp_dir().join(format!("peekture-capture-app-quit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let paths = Paths {
            root: root.clone(),
            portable: true,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let mut h = egui_kittest::Harness::builder().build_eframe(move |cc| {
            let app = CaptureApp::new(cc, paths, Settings::default(), rx, false, None);
            Recorder {
                app,
                frames: Vec::new(),
            }
        });
        h.step();
        let ctx = h.ctx.clone();
        let waits = peekture_ui_common::settings::CaptureOptions {
            delay_secs: 600,
            ..Default::default()
        };
        h.state_mut().app.capture.start(&ctx, waits);
        tx.send(Event::QuitWhenIdle(true)).unwrap();
        h.step();
        h.step();
        assert!(h.state().app.capture.is_busy() && !h.state().app.quitting);
        // The update gave up waiting: the hotkeys go on working.
        tx.send(Event::QuitWhenIdle(false)).unwrap();
        h.step();
        h.state_mut().app.capture.cancel(&ctx);
        h.step();
        assert!(!h.state().app.capture.is_busy() && !h.state().app.quitting);
        tx.send(Event::QuitWhenIdle(true)).unwrap();
        h.step();
        assert!(h.state().app.quitting);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_capture_is_saved_before_it_is_copied() {
        let root =
            std::env::temp_dir().join(format!("peekture-capture-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let paths = Paths {
            root: root.clone(),
            portable: true,
        };
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(730.0, 350.0))
            .build_eframe(move |cc| Recorder {
                app: CaptureApp::new(cc, paths, Settings::default(), rx, false, None),
                frames: Vec::new(),
            });
        let app = &mut h.state_mut().app;
        let inbox = Inbox::new(app.inbox.dir());
        let captured = || Captured {
            image: image::RgbaImage::new(3, 2),
            source: None,
            options: peekture_ui_common::settings::CaptureOptions {
                copy_to_clipboard: true,
                ..Default::default()
            },
        };
        let mut waiting = None;
        app.capture.notice = Some("It ends early.".into());
        let kept = app.keep(captured(), |_| waiting = Some(inbox.pending().len()));
        assert!(kept.is_ok());
        assert_eq!(waiting, Some(1));
        assert!(app.capture.notice.is_some());

        // Not saved (a file where the inbox was): copied, and not said to be kept.
        std::fs::remove_dir_all(inbox.dir()).unwrap();
        std::fs::write(inbox.dir(), b"").unwrap();
        let mut copied = false;
        assert!(app.keep(captured(), |_| copied = true).is_err());
        assert!(copied);
        assert!(app.capture.notice.is_none());
        drop(h);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_window_stays_hidden_after_the_first_frame() {
        // eframe shows the main window after its first painted frame, also
        // when it was created hidden: that frame hides it again, or the
        // closed Capture Window showed as an empty black window at start.
        let hidden = run("hidden", false);
        assert_eq!(hidden.first(), Some(&vec![false]));
        assert!(hidden.iter().skip(1).all(Vec::is_empty), "{hidden:?}");
        // Shown at start, it is left alone.
        let shown = run("shown", true);
        assert!(shown.iter().all(Vec::is_empty), "{shown:?}");
    }
}
