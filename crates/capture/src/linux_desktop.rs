//! What a Linux desktop is asked over D-Bus: a picture of a Wayland desktop,
//! and whether anything shows tray icons.

use crate::{CaptureError, Result};
use image::RgbaImage;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

const PORTAL: &str = "org.freedesktop.portal.Desktop";

/// Whether this is a Wayland desktop: no program can read the screen itself.
pub fn is_wayland() -> bool {
    let is = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v.contains(value));
    is("XDG_SESSION_TYPE", "wayland") || is("WAYLAND_DISPLAY", "wayland")
}

/// The whole desktop in one picture, with all its pixels. `None` when it
/// cannot be had this way (no portal); an error when the user refused.
pub fn picture() -> Result<Option<RgbaImage>> {
    match ask_portal() {
        Ok((0, Some(file))) => {
            let image = image::open(&file);
            // The portal leaves it in the user's pictures.
            if let Err(e) = std::fs::remove_file(&file) {
                log::warn!("{} is left behind: {e}", file.display());
            }
            Ok(image
                .map_err(|e| log::warn!("the desktop's picture cannot be read: {e}"))
                .ok()
                .map(|i| i.to_rgba8()))
        }
        Ok((1, _)) => Err(CaptureError::Backend(
            "the desktop did not allow taking a picture of the screen".into(),
        )),
        Ok((code, _)) => {
            log::warn!("the desktop took no picture (answer {code})");
            Ok(None)
        }
        Err(e) => {
            log::warn!("the desktop cannot be asked for a picture: {e}");
            Ok(None)
        }
    }
}

/// The portal's answer to a request for a screenshot (0 is yes, 1 no), and
/// the file it is in.
fn ask_portal() -> zbus::Result<(u32, Option<std::path::PathBuf>)> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let bus = Connection::session()?;
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let token = format!("peekture_{}_{n}", std::process::id());
    let me = bus.unique_name().map(|n| n.trim_start_matches(':'));
    let me = me.unwrap_or_default().replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{me}/{token}");
    // Listened to before it is asked: the answer may come at once.
    let request = Proxy::new(&bus, PORTAL, path, "org.freedesktop.portal.Request")?;
    let mut answers = request.receive_signal("Response")?;
    let options = HashMap::from([
        ("handle_token", Value::from(token.as_str())),
        ("interactive", Value::from(false)),
    ]);
    let desktop = "/org/freedesktop/portal/desktop";
    Proxy::new(&bus, PORTAL, desktop, "org.freedesktop.portal.Screenshot")?
        .call_method("Screenshot", &("", options))?;
    let answer = answers
        .next()
        .ok_or_else(|| zbus::Error::Failure("no answer".into()))?;
    let body = answer.body();
    let (code, mut found): (u32, HashMap<String, OwnedValue>) = body.deserialize()?;
    let file = found
        .remove("uri")
        .and_then(|uri| String::try_from(uri).ok())
        .and_then(|uri| url::Url::parse(&uri).ok())
        .and_then(|uri| uri.to_file_path().ok());
    Ok((code, file))
}

/// Whether the desktop shows tray icons: in a panel of today, or in the X11
/// tray of an older one, where the icon goes when there is no other.
pub fn shows_tray_icons() -> bool {
    let (tx, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let shown = panel_shows_icons().unwrap_or_else(|e| {
            log::info!("no tray in a panel: {e}");
            false
        });
        let _ = tx.send(shown || x11_tray().unwrap_or(false));
    });
    // A panel that hangs is there, but must not hold up the program.
    let long = std::time::Duration::from_secs(2);
    answer.recv_timeout(long).unwrap_or(true)
}

fn panel_shows_icons() -> zbus::Result<bool> {
    let watcher = "org.kde.StatusNotifierWatcher";
    let bus = Connection::session()?;
    Proxy::new(&bus, watcher, "/StatusNotifierWatcher", watcher)?
        .get_property("IsStatusNotifierHostRegistered")
}

/// Whether a program holds the X11 tray; `None` without X11.
fn x11_tray() -> Option<bool> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    let (x11, screen) = x11rb::connect(None).ok()?;
    let name = format!("_NET_SYSTEM_TRAY_S{screen}");
    let tray = x11.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?;
    let owner = x11.get_selection_owner(tray.atom).ok()?.reply().ok()?;
    Some(owner.owner != x11rb::NONE)
}
