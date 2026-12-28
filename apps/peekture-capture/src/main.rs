//! Peekture Capture: the tray icon, the global capture hotkeys, the Capture
//! Window and the capture flow, in a small program of its own that keeps
//! running while the Editor is closed.
//!
//! A finished capture goes to the inbox (`<data>/inbox/`) and on to the
//! Editor (`peekture`), which alone writes the Library. One Capture program
//! runs per data folder: a later launch shows the running one's Capture
//! Window, or starts a capture with `--capture [--mode MODE]`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

use app::{CaptureApp, Event};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use peekture_ui_common::instance::{self, CAPTURE, Claim, Request};
use peekture_ui_common::logs;
use peekture_ui_common::{CaptureMode, Paths, Settings};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

/// Lets OS callbacks (hotkey, tray, the instance link) wake the UI.
static EGUI_CTX: OnceLock<egui::Context> = OnceLock::new();

fn wake() {
    if let Some(ctx) = EGUI_CTX.get() {
        ctx.request_repaint();
    }
}

/// How long the tray menu takes to leave the screen.
const MENU_FADE: std::time::Duration = std::time::Duration::from_millis(250);

/// Command-line arguments.
#[derive(Debug, Default, PartialEq)]
struct Args {
    /// `--capture`: start a capture right away.
    capture: bool,
    /// `--mode MODE`: with `--capture`, this mode instead of the Capture
    /// Window's (`Region`, `Fullscreen`, …).
    mode: Option<CaptureMode>,
    /// `--in-tray`: started again after an update; no window.
    in_tray: bool,
}

impl Args {
    fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut out = Args::default();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--capture" => out.capture = true,
                "--in-tray" => out.in_tray = true,
                "--mode" => match it.next().map(|m| serde_json::from_value(m.into())) {
                    Some(Ok(m)) => out.mode = Some(m),
                    _ => log::error!("--mode expects a capture mode (Region, Fullscreen, …)"),
                },
                other => log::warn!("ignoring argument {other:?}"),
            }
        }
        out
    }

    /// What a later launch asks of the running Capture program.
    fn request(&self) -> Request {
        if self.capture {
            Request::Capture(self.mode)
        } else if self.in_tray {
            Request::Stay
        } else {
            Request::ShowWindow
        }
    }

    /// Whether the Capture Window shows at start: started by hand (Start Menu,
    /// Explorer), as for a later launch ([`Request::ShowWindow`]); not when
    /// the Editor's New Capture starts it for a capture (`--capture`), or an
    /// update starts it again (`--in-tray`). Nothing else starts the program
    /// (`a_start_by_hand_shows_the_capture_window`).
    fn shows_window(&self) -> bool {
        !self.capture && !self.in_tray
    }
}

fn main() -> eframe::Result<()> {
    let paths = Paths::detect();
    logs::start(&paths.root, "capture");
    logs::keep_crashes(
        &paths.root,
        "Peekture Capture",
        "crash-capture.log",
        no_tray,
    );
    let args = Args::parse(std::env::args().skip(1));
    if instance::updating(&paths.root) {
        log::info!("an update is being put in place; it starts Peekture");
        return Ok(());
    }

    let lock = match instance::claim(&paths.root, CAPTURE) {
        Ok(Claim::First(lock)) => Some(lock),
        Ok(Claim::Running) => {
            if let Err(e) = instance::hand_over(&paths.root, CAPTURE, &args.request()) {
                app::message_and_wait(&format!(
                    "{e}\n\nExit it from its tray icon (without one, close its window), \
                     then try again."
                ));
            }
            return Ok(());
        }
        Err(e) => {
            log::warn!("single-instance lock unavailable ({e}); starting anyway");
            None
        }
    };

    let (tx, rx) = channel::<Event>();
    let link_tx = Mutex::new(tx.clone());
    let _instance = lock.and_then(|lock| {
        lock.serve(move |req| {
            let ev = match req {
                Request::Capture(mode) => Event::Capture(mode),
                Request::ShowWindow => Event::ShowWindow,
                Request::Quit => Event::QuitWhenIdle(true),
                Request::Stay => Event::QuitWhenIdle(false),
                Request::Open(_) | Request::Captured => {
                    return Err("this is the Capture program, not the Editor".into());
                }
            };
            if let Ok(tx) = link_tx.lock() {
                let _ = tx.send(ev);
            }
            wake();
            Ok(())
        })
        .map_err(|e| log::warn!("the Editor cannot reach this Capture program: {e}"))
        .ok()
    });
    if args.capture {
        let _ = tx.send(Event::Capture(args.mode));
    }

    let settings = Settings::load(&paths);
    let (hotkeys, notice) = register_hotkeys(&settings.capture_hotkey, &tx);

    let (icon_rgba, iw, ih) =
        peekture_ui_common::app_icon_rgba(peekture_ui_common::AppIcon::Capture, 64);
    let window_icon = egui::IconData {
        rgba: icon_rgba,
        width: iw,
        height: ih,
    };
    // The main window is the Capture Window; the capture flow borrows it for
    // the overlay. Hidden unless the Capture Window shows at start.
    let show = args.shows_window();
    let options = eframe::NativeOptions {
        viewport: window(show).with_icon(Arc::new(window_icon)),
        window_builder: Some(Box::new(own_size)),
        wgpu_options: wgpu_config(),
        event_loop_builder: event_loop_hook(),
        ..Default::default()
    };
    eframe::run_native(
        app::TITLE,
        options,
        Box::new(move |cc| {
            let _ = EGUI_CTX.set(cc.egui_ctx.clone());
            // The tray shows it at 16 to 24 pixels: the drawing made for that.
            let (rgba, w, h) =
                peekture_ui_common::app_icon_rgba(peekture_ui_common::AppIcon::Capture, 24);
            let tray = start_tray(&tx, rgba, w, h);
            let mut app = CaptureApp::new(cc, paths, settings, rx, show, notice);
            let has_icon = tray.is_some();
            app.tray_shown = Box::new(move || {
                (has_icon || TRAY_RUNS.load(Ordering::Relaxed))
                    && peekture_capture::shows_tray_icons()
            });
            Ok(Box::new(app::WithTray {
                app,
                _tray: tray,
                _hotkeys: hotkeys,
            }))
        }),
    )
}

/// The Capture Window. It has nothing to show on a whole screen, so it cannot
/// be maximized.
fn window(show: bool) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(app::TITLE)
        .with_app_id("peekture-capture")
        .with_inner_size(app::initial_size())
        .with_min_inner_size([640.0, 200.0])
        .with_maximize_button(false)
        .with_visible(show)
}

/// eframe opens the window as it was last: maximized, or as large as the
/// desktop when it was the region picker then. Only the place is kept
/// (`the_window_opens_at_its_own_size`).
fn own_size(as_it_was: egui::ViewportBuilder) -> egui::ViewportBuilder {
    as_it_was
        .with_inner_size(app::initial_size())
        .with_maximized(false)
        .with_fullscreen(false)
}

/// On a Wayland desktop, use its X11 layer when it has one: Wayland lets no
/// program hide its window or place it, and the capture flow does both (the
/// Capture Window would stay in every picture).
fn event_loop_hook() -> Option<eframe::EventLoopBuilderHook> {
    #[cfg(target_os = "linux")]
    if std::env::var("DISPLAY").is_ok_and(|d| !d.is_empty() && x11_answers(&d)) {
        use winit::platform::x11::EventLoopBuilderExtX11;
        return Some(Box::new(|builder| {
            builder.with_x11();
        }));
    }
    None
}

/// Whether the X11 display `name` can be used. With one that is gone the
/// program did not start, though it could do without on Wayland; where there
/// is no Wayland it is tried in any case.
#[cfg(target_os = "linux")]
fn x11_answers(name: &str) -> bool {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixStream};
    let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    let Some((host, screen)) = name.rsplit_once(':') else {
        return true;
    };
    if !on_wayland || !matches!(host, "" | "unix") {
        return true;
    }
    let number = screen.split('.').next().unwrap_or(screen);
    let path = format!("/tmp/.X11-unix/X{number}");
    UnixStream::connect(&path).is_ok()
        || SocketAddr::from_abstract_name(&path).is_ok_and(|a| UnixStream::connect_addr(&a).is_ok())
}

/// Prefer DX12 (then OpenGL) on Windows: some Intel Vulkan drivers crash
/// during surface setup (the Editor does the same). `WGPU_BACKEND` still
/// overrides this.
///
/// On DX12, a composition swap chain ([`dx12_presentation`]). One frame
/// queued, not two: each step of the Capture Window's height reaches the
/// screen a frame sooner, and the steps are smaller (measured on screen: with
/// two, some steps were three frames' worth, and a growing window showed its
/// new edge black for a frame in half the runs).
fn wgpu_config() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, wgpu};
    let mut cfg = WgpuConfiguration {
        surface: eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY,
        ..Default::default()
    };
    if let WgpuSetup::CreateNew(c) = &mut cfg.wgpu_setup {
        c.instance_descriptor
            .backend_options
            .dx12
            .presentation_system = dx12_presentation();
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            c.instance_descriptor.backends = wgpu::Backends::DX12 | wgpu::Backends::GL;
        }
    }
    cfg
}

/// The DX12 swap chain: a composition one (DirectComposition), unless
/// `WGPU_DX12_PRESENTATION_SYSTEM` says otherwise. It is cut off at the
/// window's edge instead of stretched to it: a window swap chain showed the
/// growing or shrinking Capture Window stretched or squeezed for a frame each
/// step (measured on screen), and the composition one, kept taller than the
/// window, shows it steady (`CaptureApp`'s `tall_surface`).
pub(crate) fn dx12_presentation() -> eframe::egui_wgpu::wgpu::Dx12SwapchainKind {
    use eframe::egui_wgpu::wgpu::Dx12SwapchainKind;
    Dx12SwapchainKind::from_env().unwrap_or(Dx12SwapchainKind::DxgiFromVisual)
}

/// The capture hotkey from the settings (Print Screen by default), Ctrl+Shift+C
/// as an alternative, and Shift+Print Screen for the whole screen. Also what
/// the user is to be told once the program runs: on macOS no message box
/// opens before.
fn register_hotkeys(
    key: &str,
    tx: &Sender<Event>,
) -> (Option<GlobalHotKeyManager>, Option<String>) {
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(e) => {
            log::warn!("global hotkeys unavailable: {e}");
            return (None, None);
        }
    };
    let mut notice = None;
    let main = HotKey::from_str(key).unwrap_or_else(|e| {
        log::warn!("capture hotkey {key:?} not understood ({e}); using Print Screen");
        HotKey::new(None, Code::PrintScreen)
    });
    let capture_keys = [
        main,
        HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyC),
    ];
    let fullscreen_key = HotKey::new(Some(Modifiers::SHIFT), Code::PrintScreen);
    for k in capture_keys.iter().chain([&fullscreen_key]) {
        if let Err(e) = manager.register(*k) {
            log::warn!("could not register hotkey {k:?}: {e}");
            // The main key failing leaves capturing without its key, silently
            // otherwise: usually another program (an older Peekture) has it.
            if k == &main {
                notice = Some(format!(
                    "The capture key {key} is taken by another program, so it does nothing \
                     here ({e}).\n\nIf an older Peekture is still running, exit it from its \
                     tray icon, then start Peekture Capture again. The Capture Window \
                     still works."
                ));
            }
        }
    }
    let capture_ids: Vec<u32> = capture_keys.iter().map(|k| k.id()).collect();
    let fullscreen_id = fullscreen_key.id();
    let hk_tx = Mutex::new(tx.clone());
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state != HotKeyState::Pressed {
            return;
        }
        let ev = if e.id == fullscreen_id {
            Some(Event::Capture(Some(CaptureMode::Fullscreen)))
        } else if capture_ids.contains(&e.id) {
            Some(Event::Capture(None))
        } else {
            None
        };
        if let (Some(ev), Ok(tx)) = (ev, hk_tx.lock()) {
            let _ = tx.send(ev);
            wake();
        }
    }));
    (Some(manager), notice)
}

/// Whether the tray icon of its own thread was made (Linux).
static TRAY_RUNS: AtomicBool = AtomicBool::new(false);

/// The tray icon. On Windows and macOS it must be made on the event-loop
/// thread, and lives as long as the returned value. On Linux it is a GTK
/// menu, which needs GTK running, and the event loop is not GTK's: it gets a
/// thread of its own there. What goes wrong on that thread (no GTK, no
/// indicator library) costs the icon, not the program.
fn start_tray(tx: &Sender<Event>, rgba: Vec<u8>, w: u32, h: u32) -> Option<tray_icon::TrayIcon> {
    #[cfg(target_os = "linux")]
    {
        let tx = tx.clone();
        let started = std::thread::Builder::new()
            .name(TRAY_THREAD.into())
            .spawn(move || {
                if let Err(e) = gtk::init() {
                    log::warn!("tray icon unavailable: {e}");
                    return;
                }
                let tray = build_tray(&tx, rgba, w, h);
                TRAY_RUNS.store(tray.is_some(), Ordering::Relaxed);
                gtk::main();
            });
        if let Err(e) = started {
            log::warn!("tray icon unavailable: {e}");
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    build_tray(tx, rgba, w, h)
}

/// Whether `e` is a left click on the tray icon, which opens the Capture
/// Window; the menu is for the right button. On Linux the desktop decides, and
/// tells of no clicks.
fn opens_window(e: &TrayIconEvent) -> bool {
    matches!(
        e,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

fn build_tray(tx: &Sender<Event>, rgba: Vec<u8>, w: u32, h: u32) -> Option<tray_icon::TrayIcon> {
    let menu = Menu::new();
    let capture = MenuItem::new("New Capture", true, None);
    let region = MenuItem::new("Capture Region", true, None);
    let full = MenuItem::new("Capture Fullscreen", true, None);
    let window = MenuItem::new("Capture Window…", true, None);
    let editor = MenuItem::new("Open Editor", true, None);
    let quit = MenuItem::new("Exit Peekture Capture", true, None);
    let _ = menu.append_items(&[
        &capture,
        &region,
        &full,
        &PredefinedMenuItem::separator(),
        &window,
        &editor,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let ids = [
        (capture.id().clone(), Event::Capture(None)),
        (
            region.id().clone(),
            Event::Capture(Some(CaptureMode::Region)),
        ),
        (
            full.id().clone(),
            Event::Capture(Some(CaptureMode::Fullscreen)),
        ),
        (window.id().clone(), Event::ShowWindow),
        (editor.id().clone(), Event::OpenEditor),
        (quit.id().clone(), Event::Quit),
    ];
    let menu_tx = Mutex::new(tx.clone());
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let Some((_, ev)) = ids.iter().find(|(id, _)| *id == e.id) else {
            return;
        };
        let (ev, tx) = (*ev, menu_tx.lock().ok().map(|tx| tx.clone()));
        let send = move || {
            if let Some(tx) = tx {
                let _ = tx.send(ev);
            }
            wake();
        };
        // Windows fades this menu out: it would be in the picture.
        if matches!(ev, Event::Capture(_)) {
            std::thread::spawn(move || {
                std::thread::sleep(MENU_FADE);
                send();
            });
        } else {
            send();
        }
    }));
    let click_tx = Mutex::new(tx.clone());
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if opens_window(&e) {
            if let Ok(tx) = click_tx.lock() {
                let _ = tx.send(Event::ShowWindow);
            }
            wake();
        }
    }));
    let icon = tray_icon::Icon::from_rgba(rgba, w, h).ok()?;
    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("Peekture Capture — Print Screen to capture")
        .with_icon(icon)
        .build()
    {
        Ok(t) => Some(t),
        Err(e) => {
            log::warn!("tray icon unavailable: {e}");
            None
        }
    }
}

/// A panic there before there is an icon is no crash: it is how a missing
/// indicator library is told, at every start.
const TRAY_THREAD: &str = "tray";

/// Whether a panic only says that there is no tray icon.
fn no_tray(info: &std::panic::PanicHookInfo<'_>) -> bool {
    let no_tray =
        std::thread::current().name() == Some(TRAY_THREAD) && !TRAY_RUNS.load(Ordering::Relaxed);
    if no_tray {
        log::warn!("tray icon unavailable: {info}");
    }
    no_tray
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_opens_at_its_own_size() {
        assert_eq!(window(true).maximize_button, Some(false));
        let was = window(true)
            .with_position([300.0, 200.0])
            .with_inner_size([3840.0, 1081.0])
            .with_maximized(true)
            .with_fullscreen(true);
        let opens = own_size(was);
        assert_eq!(opens.inner_size, Some(app::initial_size()));
        assert_eq!(opens.maximized, Some(false));
        assert_eq!(opens.fullscreen, Some(false));
        assert_eq!(opens.position, Some(egui::pos2(300.0, 200.0)));
    }

    #[test]
    fn a_left_click_on_the_tray_icon_opens_the_window() {
        let click = |button, button_state| TrayIconEvent::Click {
            id: tray_icon::TrayIconId::new("1"),
            position: Default::default(),
            rect: Default::default(),
            button,
            button_state,
        };
        // Once, as the button goes up.
        assert!(opens_window(&click(
            MouseButton::Left,
            MouseButtonState::Up
        )));
        assert!(!opens_window(&click(
            MouseButton::Left,
            MouseButtonState::Down
        )));
        assert!(!opens_window(&click(
            MouseButton::Right,
            MouseButtonState::Up
        )));
    }

    /// The Capture Window's tall swap chain (`peekture_capture::keep_surface_tall`)
    /// relies on how these libraries read the window's size: winit hands
    /// `WM_SIZE`'s size to the renderer (eframe, egui-wgpu), egui-winit lays
    /// out from the window's real client area, and the composition swap chain
    /// (wgpu-hal) is cut off at the window's edge. Checked on screen with
    /// these versions; no test can open the window. After updating one, open
    /// and close the presets drawer on screen (no wobble, no black edge,
    /// nothing cut off), then update its version here.
    #[test]
    fn the_tall_swap_chain_was_checked_on_screen_with_these_libraries() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock");
        let lock = std::fs::read_to_string(path).unwrap();
        let versions: Vec<(&str, &str)> = lock
            .lines()
            .zip(lock.lines().skip(1))
            .filter_map(|(name, version)| {
                Some((
                    name.strip_prefix("name = \"")?.strip_suffix('"')?,
                    version.strip_prefix("version = \"")?.strip_suffix('"')?,
                ))
            })
            .collect();
        for checked in [
            ("eframe", "0.36.2"),
            ("egui-winit", "0.36.2"),
            ("egui-wgpu", "0.36.2"),
            ("winit", "0.30.13"),
            ("wgpu-hal", "30.0.1"),
        ] {
            let (name, _) = checked;
            let used: Vec<_> = versions.iter().filter(|(n, _)| *n == name).collect();
            assert_eq!(
                used,
                [&checked],
                "{name} changed: check the Capture Window's presets drawer on screen, then update this test"
            );
        }
    }

    #[test]
    fn arguments() {
        let a = Args::parse(["--capture", "--mode", "Region"].map(String::from));
        assert_eq!(a.request(), Request::Capture(Some(CaptureMode::Region)));
        assert_eq!(
            Args::parse(["--capture"].map(String::from)).request(),
            Request::Capture(None)
        );
        assert_eq!(Args::parse(Vec::new()).request(), Request::ShowWindow);
        let bad = Args::parse(["--capture", "--mode", "Sideways"].map(String::from));
        assert_eq!(bad.request(), Request::Capture(None));
    }

    #[test]
    fn a_start_by_hand_shows_the_capture_window() {
        // Started from the Start Menu or Explorer, as a later launch does
        // (`Request::ShowWindow`). Hidden, only a tray icon appeared and the
        // program seemed not to start.
        assert!(Args::parse(Vec::new()).shows_window());
        // The Editor's New Capture starts it for a capture: no window.
        assert!(!Args::parse(["--capture"].map(String::from)).shows_window());
        // Nor after an update.
        let again = Args::parse(["--in-tray"].map(String::from));
        assert!(!again.shows_window());
        assert_eq!(again.request(), Request::Stay, "one that never ended");
    }
}
