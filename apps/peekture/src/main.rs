//! The Peekture Editor: the main window, the Library and the control channel.
//!
//! Capturing (tray icon, hotkeys, Capture Window) is the Capture program's
//! (`peekture-capture`); its captures arrive through the inbox. One Editor
//! runs per data folder.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod control_server;

use peekture_ui::{AppEvent, PeektureApp};
use peekture_ui_common::instance::{self, CAPTURE, CAPTURE_EXE, Claim, HandOverError, Request};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};

/// Lets other threads (the instance link, the control channel) wake the UI.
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
    let data = peekture_ui::Paths::detect().root;

    // One Editor per data folder: a later launch hands its files (or news
    // from the Capture program) to the running one and exits (`instance.rs`).
    let lock = match instance::claim(&data, instance::EDITOR) {
        Ok(Claim::First(lock)) => Some(lock),
        Ok(Claim::Running) => {
            already_running(&data, &args);
            return Ok(());
        }
        Err(e) => {
            log::warn!("single-instance lock unavailable ({e}); starting anyway");
            None
        }
    };
    let (tx, rx) = channel::<AppEvent>();
    let link_tx = Mutex::new(tx);
    let link = lock.and_then(|lock| {
        lock.serve(move |req| {
            let ev = match req {
                Request::Open(paths) => AppEvent::Open(paths),
                Request::Captured => AppEvent::Captured,
                Request::Capture(_) | Request::ShowWindow => {
                    return Err("this is the Editor, not the Capture program".into());
                }
            };
            if let Ok(tx) = link_tx.lock() {
                let _ = tx.send(ev);
            }
            wake();
            Ok(())
        })
        .map_err(|e| log::warn!("later launches cannot reach this Editor: {e}"))
        .ok()
    });

    // Without the link the lock is let go too.
    let locked = link.is_some();

    // The control channel (`--control PORT`), for agents and test scripts.
    let (control_tx, control_rx) = channel();
    let control =
        args.control.and_then(
            |port| match control_server::start(port, &data, control_tx, wake) {
                Ok(s) => {
                    log::info!("control channel on 127.0.0.1:{}", s.port);
                    Some(s)
                }
                Err(e) => {
                    log::error!("control channel: {e}");
                    None
                }
            },
        );
    let control_on = control.is_some();
    let control_roots = args.control_roots;
    let open = args.open;
    let take_captures = args.take_captures;

    let (icon_rgba, iw, ih) = peekture_ui::app_icon_rgba(peekture_ui::AppIcon::Editor, 64);
    let window_icon = egui::IconData {
        rgba: icon_rgba,
        width: iw,
        height: ih,
    };

    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Peekture Editor")
            .with_app_id("peekture")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([900.0, 560.0])
            .with_icon(Arc::new(window_icon))
            .with_drag_and_drop(true),
        wgpu_options: wgpu_config(),
        event_loop_builder: key_trace_hook(),
        ..Default::default()
    };
    // Saved maximised: built un-maximised and maximised unseen on the first
    // frame; maximised at creation, the window flashed white (`hold_back_maximize`).
    let maximize = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    {
        let maximize = maximize.clone();
        options.window_builder = Some(Box::new(move |b| {
            let (b, was) = peekture_ui::hold_back_maximize(b);
            maximize.store(was, Ordering::SeqCst);
            b
        }));
    }

    let result = eframe::run_native(
        "Peekture",
        options,
        Box::new(move |cc| {
            let _ = EGUI_CTX.set(cc.egui_ctx.clone());
            let mut app = PeektureApp::new(cc, Some(rx), open, locked);
            // New Capture asks the Capture program, starting it if needed.
            app.set_capture_link(Box::new(move |mode| {
                let name = mode.and_then(|m| match serde_json::to_value(m) {
                    Ok(serde_json::Value::String(s)) => Some(s),
                    _ => None,
                });
                let mut launch = vec!["--capture"];
                if let Some(m) = &name {
                    launch.extend(["--mode", m.as_str()]);
                }
                instance::ask_or_launch(
                    &data,
                    CAPTURE,
                    &Request::Capture(mode),
                    CAPTURE_EXE,
                    &launch,
                )
            }));
            if maximize.load(Ordering::SeqCst) {
                app.maximize_at_start();
            }
            if take_captures {
                app.take_captures_at_start();
            }
            if control_on {
                let roots = app.enable_control(control_rx, control_roots);
                log::info!("control channel may use files in {roots:?}");
            }
            Ok(Box::new(app))
        }),
    );
    // Removes control.json.
    drop(control);
    result
}

/// This launch found an Editor running on the same data folder: give it the
/// files (or tell it captures wait), or tell the user why not. Never start a
/// second Editor.
fn already_running(data: &Path, args: &Args) {
    let req = if args.take_captures {
        Request::Captured
    } else {
        Request::Open(args.open.clone())
    };
    let msg = match instance::hand_over(data, instance::EDITOR, &req) {
        Ok(()) => return,
        Err(HandOverError::OtherExe(exe)) => format!(
            "Peekture is already running from\n{}\n\nClose that Editor to start this copy.",
            exe.display()
        ),
        Err(HandOverError::NoAnswer(e)) => format!(
            "Peekture is already running but does not respond ({e}).\n\n\
             End it in Task Manager, then start Peekture again."
        ),
    };
    log::error!("{msg}");
    let _ = rfd::MessageDialog::new()
        .set_title("Peekture")
        .set_description(msg)
        .set_level(rfd::MessageLevel::Warning)
        .show();
}

/// Command-line arguments: files to open, and the control channel.
#[derive(Debug, Default, PartialEq)]
struct Args {
    open: Vec<PathBuf>,
    /// `--control PORT`: listen for control requests (0 = any free port).
    control: Option<u16>,
    /// `--control-root DIR`: a folder the control channel may use.
    control_roots: Vec<PathBuf>,
    /// `--take-captures`: started by the Capture program; the captures in
    /// the inbox are new, not left over.
    take_captures: bool,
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
                "--take-captures" => out.take_captures = true,
                _ => out.open.push(PathBuf::from(a)),
            }
        }
        out
    }
}

/// Diagnostics (`PEEKTURE_TRACE_KEYS=1`): log every keyboard-related Windows
/// message to `keytrace.log` in the data folder.
fn key_trace_hook() -> Option<eframe::EventLoopBuilderHook> {
    #[cfg(windows)]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        std::env::var_os("PEEKTURE_TRACE_KEYS")?;
        let path = peekture_ui::Paths::detect().root.join("keytrace.log");
        let _ = std::fs::write(&path, "");
        Some(Box::new(move |builder| {
            builder.with_msg_hook(move |msg| {
                if let Some((hwnd, m, wp, lp)) = peekture_capture::describe_raw_msg(msg) {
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
    let path = peekture_ui::Paths::detect().root.join("crash.log");
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let report = format!(
            "Peekture {} crashed at {:?}\n{info}\n\n{bt}\n\n",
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
    if cfg!(windows)
        && std::env::var_os("WGPU_BACKEND").is_none()
        && let WgpuSetup::CreateNew(c) = &mut cfg.wgpu_setup
    {
        c.instance_descriptor.backends = wgpu::Backends::DX12 | wgpu::Backends::GL;
    }
    cfg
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
        assert!(!a.take_captures);
        assert_eq!(
            Args::parse(["--control", "x"].map(String::from)).control,
            None
        );
        let c = Args::parse(["--take-captures"].map(String::from));
        assert!(c.take_captures && c.open.is_empty());
    }
}
