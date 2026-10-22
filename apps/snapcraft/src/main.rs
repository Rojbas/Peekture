//! SnapCraft desktop application entry point: window, tray icon and the
//! global capture hotkey.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use snapcraft_ui::{AppEvent, CaptureMode, SnapCraftApp};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, TrayIconBuilder, TrayIconEvent};

mod control_server;

/// Lets OS callbacks (hotkey, tray) wake the UI.
static EGUI_CTX: OnceLock<egui::Context> = OnceLock::new();

fn wake() {
    if let Some(ctx) = EGUI_CTX.get() {
        ctx.request_repaint();
    }
}

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    install_crash_log();
    let args = Args::parse(std::env::args().skip(1));
    let open = args.open;

    // The control channel (`--control PORT`), for agents and test scripts.
    let (control_tx, control_rx) = channel();
    let control = args.control.and_then(|port| {
        let data = snapcraft_ui::Paths::detect().root;
        match control_server::start(port, &data, control_tx, wake) {
            Ok(s) => {
                log::info!("control channel on 127.0.0.1:{}", s.port);
                Some(s)
            }
            Err(e) => {
                log::error!("control channel: {e}");
                None
            }
        }
    });
    let control_on = control.is_some();
    let control_roots = args.control_roots;

    let (tx, rx) = channel::<AppEvent>();

    // Global hotkeys: Print Screen = capture, Ctrl+Shift+C as an alternative.
    let hotkeys = GlobalHotKeyManager::new().ok();
    let capture_keys = [
        HotKey::new(None, Code::PrintScreen),
        HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyC),
    ];
    let fullscreen_key = HotKey::new(Some(Modifiers::SHIFT), Code::PrintScreen);
    if let Some(m) = &hotkeys {
        for k in capture_keys.iter().chain([&fullscreen_key]) {
            if let Err(e) = m.register(*k) {
                log::warn!("could not register hotkey {k:?}: {e}");
            }
        }
    }
    let capture_ids: Vec<u32> = capture_keys.iter().map(|k| k.id()).collect();
    let fullscreen_id = fullscreen_key.id();
    let hk_tx = Mutex::new(tx.clone());
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed {
            let ev = if e.id == fullscreen_id {
                Some(AppEvent::CaptureMode(CaptureMode::Fullscreen))
            } else if capture_ids.contains(&e.id) {
                Some(AppEvent::Capture)
            } else {
                None
            };
            if let (Some(ev), Ok(tx)) = (ev, hk_tx.lock()) {
                let _ = tx.send(ev);
                wake();
            }
        }
    }));

    let (icon_rgba, iw, ih) = snapcraft_ui::app_icon_rgba(64);
    let window_icon = egui::IconData {
        rgba: icon_rgba.clone(),
        width: iw,
        height: ih,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SnapCraft Editor")
            .with_app_id("snapcraft")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([900.0, 560.0])
            .with_icon(Arc::new(window_icon))
            .with_drag_and_drop(true),
        wgpu_options: wgpu_config(),
        event_loop_builder: key_trace_hook(),
        ..Default::default()
    };

    let result = eframe::run_native(
        "SnapCraft",
        options,
        Box::new(move |cc| {
            let _ = EGUI_CTX.set(cc.egui_ctx.clone());
            // The tray icon must be created on the event-loop thread.
            let tray = build_tray(&tx, icon_rgba, iw, ih);
            let mut app = SnapCraftApp::new(cc, Some(rx), open);
            if control_on {
                let roots = app.enable_control(control_rx, control_roots);
                log::info!("control channel may use files in {roots:?}");
            }
            Ok(Box::new(AppWithTray {
                app,
                _tray: tray,
                _hotkeys: hotkeys,
            }))
        }),
    );
    // Removes control.json.
    drop(control);
    result
}

/// Command-line arguments: files to open, and the control channel.
#[derive(Debug, Default, PartialEq)]
struct Args {
    open: Vec<PathBuf>,
    /// `--control PORT`: listen for control requests (0 = any free port).
    control: Option<u16>,
    /// `--control-root DIR`: a folder the control channel may use.
    control_roots: Vec<PathBuf>,
}

impl Args {
    fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut out = Args::default();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--control" => match it.next().map(|p| p.parse::<u16>()) {
                    Some(Ok(port)) => out.control = Some(port),
                    _ => log::error!("--control expects a port number"),
                },
                "--control-root" => match it.next() {
                    Some(dir) => out.control_roots.push(PathBuf::from(dir)),
                    None => log::error!("--control-root expects a folder"),
                },
                _ => out.open.push(PathBuf::from(a)),
            }
        }
        out
    }
}

/// Diagnostics (`SNAPCRAFT_TRACE_KEYS=1`): log every keyboard-related Windows
/// message to `keytrace.log` in the data folder.
fn key_trace_hook() -> Option<eframe::EventLoopBuilderHook> {
    #[cfg(windows)]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        std::env::var_os("SNAPCRAFT_TRACE_KEYS")?;
        let path = snapcraft_ui::Paths::detect().root.join("keytrace.log");
        let _ = std::fs::write(&path, "");
        Some(Box::new(move |builder| {
            builder.with_msg_hook(move |msg| {
                if let Some((hwnd, m, wp, lp)) = snapcraft_capture::describe_raw_msg(msg) {
                    let name = match m {
                        0x0100 => "WM_KEYDOWN",
                        0x0101 => "WM_KEYUP",
                        0x0102 => "WM_CHAR",
                        0x0103 => "WM_DEADCHAR",
                        0x0104 => "WM_SYSKEYDOWN",
                        0x0105 => "WM_SYSKEYUP",
                        0x0106 => "WM_SYSCHAR",
                        0x0107 => "WM_SYSDEADCHAR",
                        0x010D..=0x010F | 0x0281..=0x0291 => "WM_IME_*",
                        0x0112 => "WM_SYSCOMMAND",
                        0x0120 => "WM_MENUCHAR",
                        _ => return false,
                    };
                    let line =
                        format!("{name:<14} hwnd={hwnd:#x} wParam={wp:#06x} lParam={lp:#010x}\n");
                    let _ = std::fs::OpenOptions::new()
                        .append(true)
                        .open(&path)
                        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
                }
                false
            });
        }))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Write panics (message, location, backtrace) to `crash.log` in the data
/// folder, so crashes can be diagnosed even without a console.
fn install_crash_log() {
    let path = snapcraft_ui::Paths::detect().root.join("crash.log");
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let report = format!(
            "SnapCraft {} crashed at {:?}\n{info}\n\n{bt}\n\n",
            env!("CARGO_PKG_VERSION"),
            std::time::SystemTime::now()
        );
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, report.as_bytes()));
        default(info);
    }));
}

/// Prefer DX12 (then OpenGL) on Windows: some Intel Vulkan drivers crash
/// during surface setup. `WGPU_BACKEND` still overrides this.
fn wgpu_config() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, wgpu};
    let mut cfg = WgpuConfiguration::default();
    if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
        if let WgpuSetup::CreateNew(c) = &mut cfg.wgpu_setup {
            c.instance_descriptor.backends = wgpu::Backends::DX12 | wgpu::Backends::GL;
        }
    }
    cfg
}

struct AppWithTray {
    app: SnapCraftApp,
    _tray: Option<tray_icon::TrayIcon>,
    _hotkeys: Option<GlobalHotKeyManager>,
}

impl eframe::App for AppWithTray {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.app.ui(ui, frame);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.app.control_input_hook(ctx, raw_input);
    }
}

fn build_tray(tx: &Sender<AppEvent>, rgba: Vec<u8>, w: u32, h: u32) -> Option<tray_icon::TrayIcon> {
    let menu = Menu::new();
    let capture = MenuItem::new("New Capture", true, None);
    let region = MenuItem::new("Capture Region", true, None);
    let full = MenuItem::new("Capture Fullscreen", true, None);
    let window = MenuItem::new("Capture Window…", true, None);
    let editor = MenuItem::new("Open Editor", true, None);
    let quit = MenuItem::new("Exit SnapCraft", true, None);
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
        (capture.id().clone(), AppEvent::Capture),
        (
            region.id().clone(),
            AppEvent::CaptureMode(CaptureMode::Region),
        ),
        (
            full.id().clone(),
            AppEvent::CaptureMode(CaptureMode::Fullscreen),
        ),
        (window.id().clone(), AppEvent::ShowCaptureWindow),
        (editor.id().clone(), AppEvent::ShowEditor),
        (quit.id().clone(), AppEvent::Quit),
    ];
    let menu_tx = Mutex::new(tx.clone());
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if let Some((_, ev)) = ids.iter().find(|(id, _)| *id == e.id) {
            if let Ok(tx) = menu_tx.lock() {
                let _ = tx.send(*ev);
            }
            wake();
        }
    }));
    let click_tx = Mutex::new(tx.clone());
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } = e
        {
            if let Ok(tx) = click_tx.lock() {
                let _ = tx.send(AppEvent::ShowEditor);
            }
            wake();
        }
    }));
    let icon = tray_icon::Icon::from_rgba(rgba, w, h).ok()?;
    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("SnapCraft — Print Screen to capture")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let a = Args::parse(
            ["a.png", "--control", "0", "--control-root", "D:/x", "b.png"].map(String::from),
        );
        assert_eq!(a.open, vec![PathBuf::from("a.png"), PathBuf::from("b.png")]);
        assert_eq!(a.control, Some(0));
        assert_eq!(a.control_roots, vec![PathBuf::from("D:/x")]);
        assert_eq!(
            Args::parse(["--control", "x"].map(String::from)).control,
            None
        );
    }
}
