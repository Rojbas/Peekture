//! Screen capture backend.
//!
//! Grabs every monitor plus the list of visible top-level windows in one go,
//! so the All-in-One overlay can work on a frozen snapshot of the desktop.
//! All coordinates are physical pixels in virtual-desktop space.

use image::{RgbaImage, imageops};

#[cfg(target_os = "linux")]
mod linux_desktop;
#[cfg(any(target_os = "linux", test))]
mod linux_memory;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen capture failed: {0}")]
    Backend(String),
    #[error("no monitors found")]
    NoMonitors,
}

impl From<xcap::XCapError> for CaptureError {
    fn from(e: xcap::XCapError) -> Self {
        CaptureError::Backend(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, CaptureError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PxRect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x
            && y >= self.y
            && x < self.x + self.width as i32
            && y < self.y + self.height as i32
    }

    pub fn intersect(&self, o: &PxRect) -> Option<PxRect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.width as i32).min(o.x + o.width as i32);
        let y1 = (self.y + self.height as i32).min(o.y + o.height as i32);
        (x1 > x0 && y1 > y0).then(|| PxRect {
            x: x0,
            y: y0,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        })
    }
}

#[derive(Clone, Debug)]
pub struct MonitorInfo {
    pub name: String,
    pub rect: PxRect,
    pub scale: f32,
    pub primary: bool,
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub title: String,
    pub app: String,
    pub rect: PxRect,
}

/// A frozen snapshot of the whole virtual desktop.
pub struct DesktopShot {
    /// Composite of all monitors; pixel (0,0) is `bounds.x, bounds.y`.
    pub image: RgbaImage,
    pub bounds: PxRect,
    pub monitors: Vec<MonitorInfo>,
    /// Visible top-level windows, front-most first.
    pub windows: Vec<WindowInfo>,
    /// Cursor position at capture time (virtual-desktop pixels).
    pub cursor: Option<(i32, i32)>,
    /// How many of the image's pixels one unit is in which windows are placed:
    /// 1 but on a scaled Wayland desktop.
    pub per_unit: f32,
}

impl DesktopShot {
    /// Crop a virtual-desktop rectangle out of the snapshot.
    pub fn crop(&self, r: PxRect) -> Option<RgbaImage> {
        let r = r.intersect(&self.bounds)?;
        Some(
            imageops::crop_imm(
                &self.image,
                (r.x - self.bounds.x) as u32,
                (r.y - self.bounds.y) as u32,
                r.width,
                r.height,
            )
            .to_image(),
        )
    }

    pub fn monitor_at(&self, x: i32, y: i32) -> Option<&MonitorInfo> {
        self.monitors.iter().find(|m| m.rect.contains(x, y))
    }

    pub fn primary_monitor(&self) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.primary)
            .or(self.monitors.first())
    }

    /// The monitor the cursor is on (falls back to the primary monitor).
    pub fn active_monitor(&self) -> Option<&MonitorInfo> {
        self.cursor
            .and_then(|(x, y)| self.monitor_at(x, y))
            .or_else(|| self.primary_monitor())
    }

    /// Front-most window containing the point.
    pub fn window_at(&self, x: i32, y: i32) -> Option<&WindowInfo> {
        self.windows.iter().find(|w| w.rect.contains(x, y))
    }
}

/// Make coordinates physical pixels on HiDPI setups. GUI processes get this
/// from winit; call it early in command-line tools.
pub fn init_dpi_awareness() {
    #[cfg(windows)]
    os::init_dpi_awareness();
}

pub fn cursor_position() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        os::cursor_position()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Diagnostics: decode a raw Windows `MSG` pointer (as handed to winit's
/// message hook) into (hwnd, message, wParam, lParam).
pub fn describe_raw_msg(msg: *const std::ffi::c_void) -> Option<(isize, u32, usize, isize)> {
    #[cfg(windows)]
    {
        if msg.is_null() {
            return None;
        }
        // SAFETY: winit passes a pointer to a valid, initialized MSG for the
        // duration of the hook call; we only read plain fields from it.
        let m = unsafe { &*(msg as *const windows::Win32::UI::WindowsAndMessaging::MSG) };
        Some((m.hwnd.0 as isize, m.message, m.wParam.0, m.lParam.0))
    }
    #[cfg(not(windows))]
    {
        let _ = msg;
        None
    }
}

/// True while Ctrl+V (without Shift) is physically held down.
pub fn paste_chord_down() -> bool {
    #[cfg(windows)]
    {
        os::paste_chord_down()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// How many pixels one unit of xcap's monitor sizes is. Windows gives pixels.
/// macOS gives points and Linux divides by the scale, while the pictures have
/// all pixels: read as pixels, a picture at 200 % kept its top left quarter.
/// With several scales (macOS), the largest counts for all, so nothing gets
/// less sharp and the monitors still lie next to each other.
fn pixels_per_unit(monitors: &[xcap::Monitor]) -> f32 {
    if cfg!(windows) {
        return 1.0;
    }
    let scales = monitors.iter().filter_map(|m| m.scale_factor().ok());
    scales.filter(|s| s.is_finite()).fold(1.0, f32::max)
}

/// `rect` in units of `by` pixels, in pixels.
fn to_pixels(rect: PxRect, by: f32) -> PxRect {
    PxRect {
        x: (rect.x as f32 * by).round() as i32,
        y: (rect.y as f32 * by).round() as i32,
        width: (rect.width as f32 * by).round() as u32,
        height: (rect.height as f32 * by).round() as u32,
    }
}

fn monitor_info(m: &xcap::Monitor, by: f32) -> Result<MonitorInfo> {
    let rect = PxRect {
        x: m.x()?,
        y: m.y()?,
        width: m.width()?,
        height: m.height()?,
    };
    Ok(MonitorInfo {
        name: m.friendly_name().or_else(|_| m.name()).unwrap_or_default(),
        rect: to_pixels(rect, by),
        scale: if by == 1.0 {
            m.scale_factor().unwrap_or(1.0)
        } else {
            by
        },
        primary: m.is_primary().unwrap_or(false),
    })
}

/// Whether the desktop has a place for tray icons: some Linux desktops have
/// none.
pub fn shows_tray_icons() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_desktop::shows_tray_icons()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// The monitors. On a scaled Wayland desktop their rectangles may be in
/// larger units than pixels: those of the X11 layer, in which windows are
/// placed. [`capture_desktop`] gives pixels.
pub fn monitors() -> Result<Vec<MonitorInfo>> {
    let all = xcap::Monitor::all()?;
    let by = pixels_per_unit(&all);
    all.iter().map(|m| monitor_info(m, by)).collect()
}

/// Visible, non-minimized top-level windows, front-most first.
/// Windows whose title starts with `exclude_prefix` are skipped.
pub fn windows(exclude_prefix: Option<&str>) -> Vec<WindowInfo> {
    let Ok(all) = xcap::Window::all() else {
        return Vec::new();
    };
    // Linux gives windows in pixels, unlike its monitors.
    let by = if cfg!(target_os = "macos") {
        xcap::Monitor::all().map_or(1.0, |m| pixels_per_unit(&m))
    } else {
        1.0
    };
    let mut v: Vec<(i32, WindowInfo)> = all
        .into_iter()
        .filter_map(|w| {
            if w.is_minimized().unwrap_or(true) {
                return None;
            }
            let title = w.title().unwrap_or_default();
            if title.is_empty() || exclude_prefix.is_some_and(|p| title.starts_with(p)) {
                return None;
            }
            let rect = PxRect {
                x: w.x().ok()?,
                y: w.y().ok()?,
                width: w.width().ok()?,
                height: w.height().ok()?,
            };
            let rect = to_pixels(rect, by);
            if rect.width < 8 || rect.height < 8 {
                return None;
            }
            let info = WindowInfo {
                title,
                app: w.app_name().unwrap_or_default(),
                rect,
            };
            Some((w.z().unwrap_or(0), info))
        })
        .collect();
    v.sort_by_key(|w| std::cmp::Reverse(w.0));
    v.into_iter().map(|(_, w)| w).collect()
}

/// Capture all monitors and window geometry.
pub fn capture_desktop(exclude_prefix: Option<&str>) -> Result<DesktopShot> {
    let cursor = cursor_position();
    let windows = windows(exclude_prefix);
    let mut shots = Vec::new();
    let all = xcap::Monitor::all()?;
    let by = pixels_per_unit(&all);
    // In one piece: cut to each monitor by its size in units, a picture of a
    // scaled desktop was its top left quarter.
    #[cfg(target_os = "linux")]
    if linux_desktop::is_wayland()
        && let Some(image) = linux_desktop::picture()?
    {
        let monitors: Result<Vec<_>> = all.iter().map(|m| monitor_info(m, by)).collect();
        let shot = DesktopShot {
            bounds: PxRect {
                x: 0,
                y: 0,
                width: image.width(),
                height: image.height(),
            },
            image,
            monitors: monitors?,
            windows,
            cursor,
            per_unit: 1.0,
        };
        return Ok(in_its_pixels(shot));
    }
    for m in &all {
        let info = monitor_info(m, by)?;
        match m.capture_image() {
            Ok(img) => shots.push((info, img)),
            Err(e) => log::warn!("monitor {} capture failed: {e}", info.name),
        }
    }
    if shots.is_empty() {
        return Err(CaptureError::NoMonitors);
    }
    let (image, bounds) = compose(&shots);
    Ok(DesktopShot {
        image,
        bounds,
        monitors: shots.into_iter().map(|(m, _)| m).collect(),
        windows,
        cursor,
        per_unit: 1.0,
    })
}

/// `shot`, whose image is one picture of the whole desktop, with everything
/// where it is in that: the monitors and windows are in the units of the X11
/// layer, which on a scaled desktop may be larger than its pixels
/// (`a_picture_of_a_scaled_desktop_is_whole`).
#[cfg(any(target_os = "linux", test))]
fn in_its_pixels(mut shot: DesktopShot) -> DesktopShot {
    let area = area_of(shot.monitors.iter().map(|m| m.rect));
    let by = shot.image.width() as f32 / area.width.max(1) as f32;
    let monitors = shot.monitors.iter_mut().map(|m| &mut m.rect);
    for r in monitors.chain(shot.windows.iter_mut().map(|w| &mut w.rect)) {
        *r = to_pixels(*r, by);
    }
    let at = to_pixels(area, by);
    (shot.bounds.x, shot.bounds.y) = (at.x, at.y);
    shot.per_unit = by;
    shot
}

/// The area that `rects` cover together.
fn area_of(rects: impl Iterator<Item = PxRect> + Clone) -> PxRect {
    let x0 = rects.clone().map(|r| r.x).min().unwrap_or(0);
    let y0 = rects.clone().map(|r| r.y).min().unwrap_or(0);
    let x1 = rects.clone().map(|r| r.x + r.width as i32).max();
    let y1 = rects.map(|r| r.y + r.height as i32).max();
    PxRect {
        x: x0,
        y: y0,
        width: (x1.unwrap_or(1) - x0) as u32,
        height: (y1.unwrap_or(1) - y0) as u32,
    }
}

/// The pictures of all monitors, each at its place, and the area they cover.
/// A picture of another size than its monitor's (a less sharp monitor next to
/// a sharper one) is scaled to it; a pixel or two are only rounding.
fn compose(shots: &[(MonitorInfo, RgbaImage)]) -> (RgbaImage, PxRect) {
    let bounds = area_of(shots.iter().map(|(m, _)| m.rect));
    let mut image = RgbaImage::from_pixel(bounds.width, bounds.height, image::Rgba([0, 0, 0, 255]));
    for (m, img) in shots {
        let (w, h) = (m.rect.width, m.rect.height);
        let scaled = (img.width().abs_diff(w) > 2 || img.height().abs_diff(h) > 2)
            .then(|| imageops::resize(img, w, h, imageops::FilterType::CatmullRom));
        imageops::replace(
            &mut image,
            scaled.as_ref().unwrap_or(img),
            (m.rect.x - bounds.x) as i64,
            (m.rect.y - bounds.y) as i64,
        );
    }
    (image, bounds)
}

/// Capture one virtual-desktop rectangle (live, not from a snapshot).
/// Used for the repeated grabs of Scrolling / Panoramic capture.
pub fn capture_region(r: PxRect) -> Result<RgbaImage> {
    let mut out: Option<RgbaImage> = None;
    let mut hit = false;
    let all = xcap::Monitor::all()?;
    let by = pixels_per_unit(&all);
    #[cfg(target_os = "linux")]
    let whole = linux_desktop::is_wayland();
    #[cfg(not(target_os = "linux"))]
    let whole = false;
    if by != 1.0 || whole {
        // xcap takes the region in other units than it gives the picture in,
        // and on Wayland always from the first monitor.
        return capture_desktop(None)?
            .crop(r)
            .ok_or_else(|| CaptureError::Backend("region is outside every monitor".into()));
    }
    for m in all {
        let mr = PxRect {
            x: m.x()?,
            y: m.y()?,
            width: m.width()?,
            height: m.height()?,
        };
        let Some(part) = mr.intersect(&r) else {
            continue;
        };
        hit = true;
        let img = m.capture_region(
            (part.x - mr.x) as u32,
            (part.y - mr.y) as u32,
            part.width,
            part.height,
        )?;
        if part == r {
            return Ok(img);
        }
        let canvas = out.get_or_insert_with(|| {
            RgbaImage::from_pixel(r.width, r.height, image::Rgba([0, 0, 0, 255]))
        });
        imageops::replace(canvas, &img, (part.x - r.x) as i64, (part.y - r.y) as i64);
    }
    if !hit {
        return Err(CaptureError::Backend(
            "region is outside every monitor".into(),
        ));
    }
    out.ok_or(CaptureError::NoMonitors)
}

/// Scroll whatever is under the point `(x, y)` by `notches` mouse-wheel
/// notches (positive = down / right). Moves the cursor there first, because
/// wheel input goes to the window under the cursor.
pub fn scroll_at(x: i32, y: i32, notches: i32, horizontal: bool) -> Result<()> {
    #[cfg(windows)]
    {
        os::scroll_at(x, y, notches, horizontal)
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, notches, horizontal);
        Err(CaptureError::Backend(
            "automatic scrolling is only supported on Windows".into(),
        ))
    }
}

/// Move the mouse cursor (used to put it back after automatic scrolling).
pub fn set_cursor_position(x: i32, y: i32) {
    #[cfg(windows)]
    os::set_cursor_position(x, y);
    #[cfg(not(windows))]
    let _ = (x, y);
}

/// Exclude (or re-include) all visible top-level windows of this process
/// from screen capture, so e.g. the Panoramic control panel never shows up
/// in its own frames. Best effort; needs Windows 10 2004 or later.
pub fn exclude_own_windows_from_capture(exclude: bool) {
    #[cfg(windows)]
    os::exclude_own_windows(exclude);
    #[cfg(not(windows))]
    let _ = exclude;
}

/// Makes this process's window titled `dialog_title` a modal dialog of the
/// window `owner` (a raw `HWND`), the way Windows dialogs behave: centred
/// on it, kept above it, and the owner disabled, so a click on the owner
/// makes Windows flash the dialog. False when the dialog window does not
/// exist yet (try again next frame) or off Windows.
pub fn make_modal(owner: isize, dialog_title: &str) -> bool {
    #[cfg(windows)]
    return os::make_modal(owner, dialog_title);
    #[cfg(not(windows))]
    {
        let _ = (owner, dialog_title);
        false
    }
}

/// Lets process `pid` bring its window to the front. Windows otherwise refuses
/// that to a process the user is not interacting with, so a running Editor
/// that is handed files by a second launch could only flash in the taskbar.
/// Call it from the process the user just started, before handing over.
pub fn allow_set_foreground(pid: u32) {
    #[cfg(windows)]
    os::allow_set_foreground(pid);
    #[cfg(not(windows))]
    let _ = pid;
}

/// The user's short date and time formats in the notation of Windows
/// ("dd.MM.yyyy", "HH:mm"); `None` on other systems.
pub fn regional_formats() -> Option<(String, String)> {
    #[cfg(windows)]
    return os::regional_formats();
    #[cfg(not(windows))]
    None
}

/// The folder that the installer put Peekture in, on Windows.
pub fn installed_in() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    return os::installed_in();
    #[cfg(not(windows))]
    None
}

/// Creates the file `path`, which must not exist, for writing. Only this user
/// (and on Windows the system) may open it, from the start: it is for a secret
/// (`a_private_file_is_for_its_user_only`). Where the file system keeps no
/// permissions (a USB stick) it is a plain file.
pub fn create_private(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    #[cfg(windows)]
    os::unshared(&mut options);
    let file = options.open(path);
    // A network share may let nobody set permissions.
    #[cfg(windows)]
    let file = match file {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            std::fs::File::create_new(path)
        }
        file => file,
    };
    let file = file?;
    #[cfg(windows)]
    if let Err(e) = os::restrict_to_user(&file) {
        log::warn!("{} may be readable by other users: {e}", path.display());
    }
    Ok(file)
}

/// Keeps the swap chain of this process's window `hwnd` (a raw `HWND`) at
/// least `min_height` pixels tall. The window's size messages report its
/// client area as at least that tall, and the renderer sizes its swap chain
/// from them, so it draws past the window's bottom edge.
///
/// With a composition swap chain (DirectComposition), what lies past the
/// edge is cut off. A window that grows then uncovers what is already
/// drawn there, instead of the black Windows shows until the next frame.
/// With other swap chains, which are stretched to the window, don't use it.
///
/// Call it again to change the height (the scale can change); 0 reports the
/// real size again. Only the first window is hooked. False when the hook
/// could not be set, or off Windows.
pub fn keep_surface_tall(hwnd: isize, min_height: u32) -> bool {
    #[cfg(windows)]
    return os::keep_surface_tall(hwnd, min_height);
    #[cfg(not(windows))]
    {
        let _ = (hwnd, min_height);
        false
    }
}

/// A `WM_SIZE` `lparam` (client width in the low word, height in the high
/// one) with the height raised to `min_height`. A zero size (a minimised
/// window) stays as it is.
#[cfg_attr(not(windows), allow(dead_code))]
fn taller_size(lparam: isize, min_height: u32) -> isize {
    let (width, height) = (lparam & 0xffff, (lparam >> 16) & 0xffff);
    let min = min_height.min(0xffff) as isize;
    if width == 0 || height == 0 || height >= min {
        return lparam;
    }
    (lparam & !0xffff_0000) | (min << 16)
}

/// Cloaks this process's window `hwnd` (a raw `HWND`), or uncloaks it:
/// Windows keeps composing a cloaked window, frames and all, but leaves it
/// off the screen. Uncloaking first waits until the compositor has taken
/// the frames presented so far (up to a screen refresh), so the window shows
/// with them. False when Windows refused, or off Windows.
pub fn set_cloaked(hwnd: isize, cloaked: bool) -> bool {
    #[cfg(windows)]
    return os::set_cloaked(hwnd, cloaked);
    #[cfg(not(windows))]
    {
        let _ = (hwnd, cloaked);
        false
    }
}

/// The client area's height (pixels) of this process's window `hwnd` (a raw
/// `HWND`), as Windows has it. None when it cannot be read, or off Windows.
pub fn client_height(hwnd: isize) -> Option<u32> {
    #[cfg(windows)]
    return os::client_height(hwnd);
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// The memory this program can still get (bytes): what can still be
/// committed, what is free in memory itself, and the total memory. On
/// Windows the first is memory plus page file (an allocation past it fails
/// and ends the program); on Linux the available memory plus free swap, or
/// less where the system or a control group (a container) allows less.
/// `None` when unknown (macOS).
pub fn memory_status() -> Option<(u64, u64, u64)> {
    #[cfg(windows)]
    return os::memory_status();
    #[cfg(target_os = "linux")]
    return linux_memory::status();
    #[cfg(not(any(windows, target_os = "linux")))]
    None
}

/// Runs `ending` when the session ends (shut down, restart, sign out) and
/// the system ends the program without its own exit. On Windows, on the
/// thread of this process's window `hwnd` (a raw `HWND`) while Windows
/// waits: it ends the program as soon as `ending` returns; a cancelled
/// shutdown runs nothing. On Linux and macOS, on a thread of its own when
/// the program is told to end (SIGTERM, or SIGHUP when its session goes),
/// and the program then ends. The session is never held up or asked about.
/// Only the first call counts. False when the hook could not be set.
pub fn on_session_end(hwnd: isize, ending: Box<dyn Fn() + Send + Sync>) -> bool {
    #[cfg(windows)]
    return os::on_session_end(hwnd, ending);
    #[cfg(unix)]
    {
        let _ = hwnd;
        unix_session_end(ending)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (hwnd, ending);
        false
    }
}

/// [`on_session_end`] on Linux and macOS: a thread waits for SIGTERM or
/// SIGHUP, runs `ending` and ends the program as the signal would have.
#[cfg(unix)]
fn unix_session_end(ending: Box<dyn Fn() + Send + Sync>) -> bool {
    use signal_hook::consts::{SIGHUP, SIGTERM};
    use std::sync::atomic::{AtomicBool, Ordering};
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return false;
    }
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGHUP]) else {
        return false;
    };
    std::thread::Builder::new()
        .name("session-end".into())
        .spawn(move || {
            if let Some(signal) = signals.forever().next() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&ending));
                std::process::exit(128 + signal);
            }
        })
        .is_ok()
}

/// `WM_ENDSESSION`.
const WM_ENDSESSION: u32 = 0x0016;

/// Whether a window message says the session is ending for sure:
/// `WM_ENDSESSION` with a non-zero `wparam` (zero: the shutdown was cancelled).
#[cfg_attr(not(windows), allow(dead_code))]
fn session_ends(msg: u32, wparam: usize) -> bool {
    msg == WM_ENDSESSION && wparam != 0
}

/// Undoes [`make_modal`]: the owner takes input again.
pub fn end_modal(owner: isize) {
    #[cfg(windows)]
    os::end_modal(owner);
    #[cfg(not(windows))]
    let _ = owner;
}

#[cfg(windows)]
mod os {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, SetCursorPos,
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WHEEL_DELTA,
    };
    use windows::core::BOOL;

    pub fn set_cursor_position(x: i32, y: i32) {
        // SAFETY: plain Win32 call without pointers.
        let _ = unsafe { SetCursorPos(x, y) };
    }

    pub fn scroll_at(x: i32, y: i32, notches: i32, horizontal: bool) -> super::Result<()> {
        set_cursor_position(x, y);
        // Wheel down is a negative delta; horizontal wheel right is positive.
        let delta = if horizontal { notches } else { -notches } * WHEEL_DELTA as i32;
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta as u32,
                    dwFlags: if horizontal {
                        MOUSEEVENTF_HWHEEL
                    } else {
                        MOUSEEVENTF_WHEEL
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        // SAFETY: the slice holds one fully initialised INPUT and `cbsize` is
        // its exact size, as SendInput requires.
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent == 1 {
            Ok(())
        } else {
            Err(super::CaptureError::Backend("SendInput was blocked".into()))
        }
    }

    unsafe extern "system" fn set_affinity(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut pid = 0u32;
        // SAFETY: `hwnd` comes from EnumWindows and `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        // SAFETY: plain Win32 call without pointers.
        let me = unsafe { GetCurrentProcessId() };
        // SAFETY: `hwnd` is a live top-level window handle from EnumWindows.
        if pid == me && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            let aff = if lparam.0 != 0 {
                WDA_EXCLUDEFROMCAPTURE
            } else {
                WDA_NONE
            };
            // SAFETY: `hwnd` belongs to this process, as SetWindowDisplayAffinity requires.
            let _ = unsafe { SetWindowDisplayAffinity(hwnd, aff) };
        }
        BOOL(1)
    }

    pub fn exclude_own_windows(exclude: bool) {
        // SAFETY: the callback only uses the handles EnumWindows passes in and
        // has the required `extern "system"` signature.
        let _ = unsafe { EnumWindows(Some(set_affinity), LPARAM(exclude as isize)) };
    }

    struct Find {
        title: Vec<u16>,
        found: Option<HWND>,
    }

    unsafe extern "system" fn find_titled(hwnd: HWND, lparam: LPARAM) -> BOOL {
        use windows::Win32::UI::WindowsAndMessaging::InternalGetWindowText;
        // SAFETY: `lparam` is the `&mut Find` that `find_own_window` passes
        // and that outlives the EnumWindows call.
        let find = unsafe { &mut *(lparam.0 as *mut Find) };
        let mut pid = 0u32;
        // SAFETY: `hwnd` comes from EnumWindows and `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        // SAFETY: plain Win32 call without pointers.
        if pid != unsafe { GetCurrentProcessId() } {
            return BOOL(1);
        }
        let mut buf = [0u16; 256];
        // Reads the title without sending WM_GETTEXT: a window of another
        // thread waiting on this one would deadlock GetWindowTextW.
        // SAFETY: `buf` is a valid, writable buffer of the given length.
        let n = unsafe { InternalGetWindowText(hwnd, &mut buf) };
        if buf.get(..n.max(0) as usize) == Some(find.title.as_slice()) {
            find.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }

    fn find_own_window(title: &str) -> Option<HWND> {
        let mut find = Find {
            title: title.encode_utf16().collect(),
            found: None,
        };
        // SAFETY: the callback has the required signature and only uses
        // `find` through the pointer, which lives until EnumWindows returns.
        let _ = unsafe { EnumWindows(Some(find_titled), LPARAM(&mut find as *mut Find as isize)) };
        find.found
    }

    /// `MEMORYSTATUSEX`, declared here: the windows crate's feature for it
    /// would rebuild much of the dependency tree.
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }

    pub fn memory_status() -> Option<(u64, u64, u64)> {
        let mut s = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: `s` is a valid, writable MEMORYSTATUSEX with its length set.
        if unsafe { GlobalMemoryStatusEx(&mut s) } == 0 {
            return None;
        }
        let _ = (s.memory_load, s.total_page_file);
        let _ = (s.total_virtual, s.avail_virtual, s.avail_extended_virtual);
        Some((s.avail_page_file, s.avail_phys, s.total_phys))
    }

    /// What [`on_session_end`] runs, and the window procedure its hook replaced.
    static ENDING: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
    static ENDING_PREV_PROC: AtomicIsize = AtomicIsize::new(0);

    pub fn on_session_end(hwnd: isize, ending: Box<dyn Fn() + Send + Sync>) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_WNDPROC, GetWindowLongPtrW, SetWindowLongPtrW,
        };
        if ENDING.set(ending).is_err() {
            return false;
        }
        let window = HWND(hwnd as *mut std::ffi::c_void);
        // SAFETY: reads the window procedure of a window of this process.
        let prev = unsafe { GetWindowLongPtrW(window, GWLP_WNDPROC) };
        if prev == 0 {
            return false;
        }
        // Stored before the hook is set: it may run at once.
        ENDING_PREV_PROC.store(prev, Ordering::Relaxed);
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            session_end_proc;
        // SAFETY: `session_end_proc` is a window procedure that passes every
        // message on to `prev`, the one it replaces.
        unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, proc as usize as isize) != 0 }
    }

    /// [`on_session_end`]'s window procedure: runs `ENDING` when the session
    /// ends; everything goes on to the window's own.
    unsafe extern "system" fn session_end_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        use windows::Win32::UI::WindowsAndMessaging::{CallWindowProcW, WNDPROC};
        if super::session_ends(msg, wparam.0)
            && let Some(ending) = ENDING.get()
        {
            // A panic must not unwind into Windows; the session ends anyway.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ending));
        }
        // SAFETY: ENDING_PREV_PROC holds the window procedure this one
        // replaced, stored before this one was set; a WNDPROC is a nullable
        // function pointer, the size of an isize.
        let prev = unsafe {
            std::mem::transmute::<isize, WNDPROC>(ENDING_PREV_PROC.load(Ordering::Relaxed))
        };
        // SAFETY: passes the message on to the window's own procedure.
        unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam) }
    }

    /// The window [`keep_surface_tall`] hooked, the window procedure it
    /// replaced, and the height its size messages report at least.
    static TALL_WINDOW: AtomicIsize = AtomicIsize::new(0);
    static TALL_PREV_PROC: AtomicIsize = AtomicIsize::new(0);
    static TALL_MIN: AtomicU32 = AtomicU32::new(0);

    pub fn keep_surface_tall(hwnd: isize, min_height: u32) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_WNDPROC, GetWindowLongPtrW, SetWindowLongPtrW,
        };
        let window = HWND(hwnd as *mut std::ffi::c_void);
        let hooked = TALL_WINDOW.load(Ordering::Relaxed);
        if hooked != 0 {
            if hooked != hwnd {
                return false;
            }
            let old = TALL_MIN.swap(min_height, Ordering::Relaxed);
            if old != min_height {
                send_size(window, old.max(min_height));
            }
            return true;
        }
        // SAFETY: reads the window procedure of a window of this process.
        let prev = unsafe { GetWindowLongPtrW(window, GWLP_WNDPROC) };
        if prev == 0 {
            return false;
        }
        // Stored before the hook is set: it may run at once.
        TALL_PREV_PROC.store(prev, Ordering::Relaxed);
        TALL_MIN.store(min_height, Ordering::Relaxed);
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            tall_surface_proc;
        // SAFETY: `tall_surface_proc` is a window procedure that passes every
        // message on to `prev`, the one it replaces.
        if unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, proc as usize as isize) } == 0 {
            return false;
        }
        TALL_WINDOW.store(hwnd, Ordering::Relaxed);
        send_size(window, min_height);
        true
    }

    /// Sends the window its size again (through the hook) when its client area
    /// is less than `below` tall, so the renderer resizes its swap chain now.
    fn send_size(window: HWND, below: u32) {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, IsIconic, IsZoomed, SIZE_MAXIMIZED, SIZE_RESTORED, SendMessageW, WM_SIZE,
        };
        let mut c = RECT::default();
        // SAFETY: `c` is a valid, writable out pointer.
        if unsafe { GetClientRect(window, &mut c) }.is_err() {
            return;
        }
        // SAFETY: plain Win32 calls on a window of this process.
        let (minimised, maximised) =
            unsafe { (IsIconic(window).as_bool(), IsZoomed(window).as_bool()) };
        if minimised || c.bottom <= 0 || c.bottom as u32 >= below {
            return;
        }
        let size = (c.right as isize & 0xffff) | ((c.bottom as isize & 0xffff) << 16);
        let kind = if maximised {
            SIZE_MAXIMIZED
        } else {
            SIZE_RESTORED
        };
        // SAFETY: WM_SIZE to a window of this thread; it carries no pointers.
        unsafe {
            SendMessageW(
                window,
                WM_SIZE,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(size)),
            )
        };
    }

    /// [`keep_surface_tall`]'s window procedure: `WM_SIZE` reports the client
    /// area at least `TALL_MIN` tall; everything goes on to the window's own.
    unsafe extern "system" fn tall_surface_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        use windows::Win32::UI::WindowsAndMessaging::{CallWindowProcW, WM_SIZE, WNDPROC};
        let lparam = if msg == WM_SIZE {
            LPARAM(super::taller_size(
                lparam.0,
                TALL_MIN.load(Ordering::Relaxed),
            ))
        } else {
            lparam
        };
        // SAFETY: TALL_PREV_PROC holds the window procedure this one replaced,
        // stored before this one was set; a WNDPROC is a nullable function
        // pointer, the size of an isize.
        let prev = unsafe {
            std::mem::transmute::<isize, WNDPROC>(TALL_PREV_PROC.load(Ordering::Relaxed))
        };
        // SAFETY: passes the message on to the window's own procedure.
        unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam) }
    }

    pub fn set_cloaked(hwnd: isize, cloaked: bool) -> bool {
        use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmFlush, DwmSetWindowAttribute};
        if !cloaked {
            // SAFETY: plain call without arguments; it only waits.
            let _ = unsafe { DwmFlush() };
        }
        let value = BOOL::from(cloaked);
        // SAFETY: `value` lives across the call and its size is passed with it.
        unsafe {
            DwmSetWindowAttribute(
                HWND(hwnd as *mut std::ffi::c_void),
                DWMWA_CLOAK,
                (&raw const value).cast(),
                std::mem::size_of::<BOOL>() as u32,
            )
        }
        .is_ok()
    }

    pub fn client_height(hwnd: isize) -> Option<u32> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
        let mut c = RECT::default();
        // SAFETY: `c` is a valid, writable out pointer.
        unsafe { GetClientRect(HWND(hwnd as *mut std::ffi::c_void), &mut c) }.ok()?;
        u32::try_from(c.bottom - c.top).ok()
    }

    pub fn make_modal(owner: isize, dialog_title: &str) -> bool {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_HWNDPARENT, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos,
        };
        let Some(dialog) = find_own_window(dialog_title) else {
            return false;
        };
        let owner = HWND(owner as *mut std::ffi::c_void);
        // SAFETY: both handles are live top-level windows of this process;
        // GWLP_HWNDPARENT on a top-level window sets its owner.
        unsafe { SetWindowLongPtrW(dialog, GWLP_HWNDPARENT, owner.0 as isize) };
        let (mut o, mut d) = (RECT::default(), RECT::default());
        // SAFETY: the RECTs are valid, writable out pointers.
        let rects = unsafe {
            GetWindowRect(owner, &mut o).is_ok() && GetWindowRect(dialog, &mut d).is_ok()
        };
        if rects {
            let x = o.left + ((o.right - o.left) - (d.right - d.left)) / 2;
            let y = o.top + ((o.bottom - o.top) - (d.bottom - d.top)) / 2;
            // SAFETY: `dialog` is a live window; only its position changes.
            let _ = unsafe {
                SetWindowPos(
                    dialog,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }
        // SAFETY: `owner` is a live window of this process.
        let _ = unsafe { EnableWindow(owner, false) };
        true
    }

    pub fn allow_set_foreground(pid: u32) {
        use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
        // SAFETY: plain Win32 call without pointers; an unknown pid fails harmlessly.
        let _ = unsafe { AllowSetForegroundWindow(pid) };
    }

    pub fn regional_formats() -> Option<(String, String)> {
        use windows::Win32::Globalization::{
            GetLocaleInfoEx, LOCALE_SSHORTDATE, LOCALE_SSHORTTIME,
        };
        use windows::core::PCWSTR;
        let of = |what| {
            // Windows' own limit for these is 80.
            let mut text = [0u16; 128];
            // SAFETY: the locale is the user's (null), and the buffer is ours
            // and passed with its length.
            let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut text)) };
            // With the closing zero.
            let n = usize::try_from(n).ok()?.checked_sub(1)?;
            Some(String::from_utf16_lossy(text.get(..n)?))
        };
        Some((of(LOCALE_SSHORTDATE)?, of(LOCALE_SSHORTTIME)?))
    }

    pub fn installed_in() -> Option<std::path::PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
        use windows::core::w;
        let mut text = [0u16; 1024];
        let mut bytes = std::mem::size_of_val(&text) as u32;
        // SAFETY: the names are constants, and the buffer is ours and passed
        // with its length in bytes. The value read ends in a zero.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Peekture"),
                w!("InstallDir"),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        read.ok().ok()?;
        let path = text.split(|c| *c == 0).next()?;
        (!path.is_empty()).then(|| std::ffi::OsString::from_wide(path).into())
    }

    /// Nothing else can open the file while it is open, and its permissions can
    /// be set.
    pub fn unshared(options: &mut std::fs::OpenOptions) {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Foundation::GENERIC_WRITE;
        use windows::Win32::Storage::FileSystem::{READ_CONTROL, WRITE_DAC};
        let access = GENERIC_WRITE.0 | READ_CONTROL.0 | WRITE_DAC.0;
        options.access_mode(access).share_mode(0);
    }

    /// Full access to `file` for this user and the system, whatever its folder
    /// hands down. Others may only delete it: a file left behind on a shared
    /// drive is replaced by the next user's.
    pub fn restrict_to_user(file: &std::fs::File) -> windows::core::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows::Win32::Security::{
            DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            SetKernelObjectSecurity,
        };
        let sddl = format!("D:P(A;;FA;;;SY)(A;;FA;;;{})(A;;SD;;;AU)", user_sid()?);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the string outlives the call, and `sd` is a valid place for
        // the pointer it returns.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &windows::core::HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )?;
        }
        let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        // SAFETY: the handle is open for as long as `file` is borrowed, and `sd`
        // was made by the call above.
        let set = unsafe { SetKernelObjectSecurity(HANDLE(file.as_raw_handle()), what, sd) };
        // SAFETY: `sd` was allocated for us with `LocalAlloc` and is not used again.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        set
    }

    /// The security id of the user this process runs as ("S-1-5-21-…").
    pub fn user_sid() -> windows::core::Result<String> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows::Win32::Security::{
            GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        /// The user, and room behind it for the id it points to.
        #[repr(C)]
        struct Buffer {
            user: TOKEN_USER,
            sid: [u8; SECURITY_MAX_SID_SIZE as usize],
        }
        let mut token = HANDLE::default();
        // SAFETY: `token` is a valid place for the handle.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
        let mut buffer = Buffer {
            user: TOKEN_USER::default(),
            sid: [0; SECURITY_MAX_SID_SIZE as usize],
        };
        let size = size_of::<Buffer>() as u32;
        // SAFETY: `buffer` is writable, `size` bytes long and aligned for a
        // `TOKEN_USER`.
        let read = unsafe {
            let at = std::ptr::from_mut(&mut buffer).cast();
            GetTokenInformation(token, TokenUser, Some(at), size, &mut 0)
        };
        // SAFETY: `token` was opened above and is not used again.
        let _ = unsafe { CloseHandle(token) };
        read?;
        let mut text = windows::core::PWSTR::null();
        // SAFETY: the id lies in `buffer`, and `text` is a valid place for the
        // pointer to the string.
        unsafe { ConvertSidToStringSidW(buffer.user.User.Sid, &mut text)? };
        // SAFETY: `text` is the zero-terminated string made above.
        let sid = unsafe { text.to_string() };
        // SAFETY: allocated for us with `LocalAlloc`, not used again.
        unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        Ok(sid?)
    }

    pub fn end_modal(owner: isize) {
        use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
        let owner = HWND(owner as *mut std::ffi::c_void);
        // SAFETY: `owner` is a window handle of this process; enabling a
        // destroyed handle fails harmlessly.
        let _ = unsafe { EnableWindow(owner, true) };
    }
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    pub fn init_dpi_awareness() {
        // SAFETY: plain Win32 call without pointers; failure (already set) is harmless.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    }

    pub fn paste_chord_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT};
        // SAFETY: GetAsyncKeyState only reads global key state; no pointers involved.
        let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
        down(VK_CONTROL.0 as i32) && down(b'V' as i32) && !down(VK_SHIFT.0 as i32)
    }

    pub fn cursor_position() -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: `p` is a valid, writable POINT for the duration of the call.
        unsafe { GetCursorPos(&mut p) }.ok()?;
        Some((p.x, p.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// macOS gives the size of a sharp screen in points and its picture in
    /// pixels: all of the picture is kept, and a less sharp screen next to it
    /// is scaled to fill its place.
    #[test]
    fn a_sharp_screen_is_captured_whole() {
        let info = |x, by| MonitorInfo {
            name: String::new(),
            rect: to_pixels(
                PxRect {
                    x,
                    y: 0,
                    width: 20,
                    height: 10,
                },
                by,
            ),
            scale: by,
            primary: x == 0,
        };
        let (red, blue) = (image::Rgba([255, 0, 0, 255]), image::Rgba([0, 0, 255, 255]));
        let mut sharp = RgbaImage::from_pixel(40, 20, red);
        sharp.put_pixel(39, 19, blue);
        let plain = RgbaImage::from_pixel(20, 10, blue);
        let (image, bounds) = compose(&[(info(0, 2.0), sharp), (info(20, 2.0), plain)]);
        assert_eq!((bounds.width, bounds.height), (80, 20));
        assert_eq!(*image.get_pixel(0, 0), red);
        assert_eq!(
            *image.get_pixel(39, 19),
            blue,
            "the sharp screen's last pixel"
        );
        assert_eq!(*image.get_pixel(40, 0), blue);
        assert_eq!(
            *image.get_pixel(79, 19),
            blue,
            "the other screen fills its place"
        );
    }

    /// Linux and macOS end a session's programs with SIGTERM (SIGHUP when
    /// the terminal goes): what [`on_session_end`] was given runs first, then
    /// the program ends as the signal would have ended it. Runs itself as the
    /// program to end.
    #[cfg(unix)]
    #[test]
    fn the_session_end_runs_before_a_terminated_program_ends() {
        use std::time::{Duration, Instant};
        if let Some(out) = std::env::var_os("PEEKTURE_SESSION_END_CHILD") {
            let out = std::path::PathBuf::from(out);
            let written = out.clone();
            let hooked = on_session_end(
                0,
                Box::new(move || {
                    std::fs::write(&written, b"written").ok();
                }),
            );
            std::fs::write(out.with_extension("ready"), [u8::from(hooked)]).ok();
            std::thread::sleep(Duration::from_secs(30));
            return;
        }
        let out = std::env::temp_dir().join(format!("peekture-session-end-{}", std::process::id()));
        std::fs::remove_file(&out).ok();
        std::fs::remove_file(out.with_extension("ready")).ok();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::the_session_end_runs_before_a_terminated_program_ends",
            ])
            .env("PEEKTURE_SESSION_END_CHILD", &out)
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !out.with_extension("ready").exists() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the child never got ready"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            std::fs::read(out.with_extension("ready")).unwrap(),
            [1],
            "not hooked"
        );
        let kill = std::process::Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(kill.success());
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(128 + 15), "{status:?}");
        assert_eq!(std::fs::read(&out).unwrap(), b"written");
        std::fs::remove_file(&out).ok();
        std::fs::remove_file(out.with_extension("ready")).ok();
    }

    /// Two monitors at 200 %, as GNOME's X11 layer tells of them: in units of
    /// two pixels. Only the top left quarter was in the picture.
    #[test]
    fn a_picture_of_a_scaled_desktop_is_whole() {
        let rect = |x, y, width, height| PxRect {
            x,
            y,
            width,
            height,
        };
        let monitor = |x| MonitorInfo {
            name: String::new(),
            rect: rect(x, 0, 960, 540),
            scale: 2.0,
            primary: x == 0,
        };
        let shot = |by: u32| {
            in_its_pixels(DesktopShot {
                image: RgbaImage::new(1920 * by, 540 * by),
                bounds: rect(0, 0, 1920 * by, 540 * by),
                monitors: vec![monitor(0), monitor(960)],
                windows: vec![WindowInfo {
                    title: String::new(),
                    app: String::new(),
                    rect: rect(1000, 10, 300, 200),
                }],
                cursor: None,
                per_unit: 1.0,
            })
        };
        let scaled = shot(2);
        assert_eq!(scaled.monitors[1].rect, rect(1920, 0, 1920, 1080));
        assert_eq!(scaled.windows[0].rect, rect(2000, 20, 600, 400));
        assert_eq!((scaled.per_unit, shot(1).per_unit), (2.0, 1.0));
        assert_eq!(scaled.bounds, rect(0, 0, 3840, 1080));
        let second = scaled.crop(scaled.monitors[1].rect).unwrap();
        assert_eq!(second.dimensions(), (1920, 1080));
        // Where the units are pixels, all stays as it is.
        assert_eq!(shot(1).monitors[1].rect, rect(960, 0, 960, 540));
        assert_eq!(shot(1).windows[0].rect, rect(1000, 10, 300, 200));
    }

    /// Another user must not read it, not even while it is written.
    #[test]
    fn a_private_file_is_for_its_user_only() {
        let path = std::env::temp_dir().join(format!("peekture-private-{}", std::process::id()));
        std::fs::remove_file(&path).ok();
        let mut file = create_private(&path).unwrap();
        #[cfg(windows)]
        assert!(std::fs::File::open(&path).is_err(), "open to others");
        std::io::Write::write_all(&mut file, b"secret").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        drop(file);
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        #[cfg(windows)]
        {
            let sid = os::user_sid().unwrap();
            let expected = format!("D:P(A;;FA;;;SY)(A;;FA;;;{sid})(A;;SD;;;AU)");
            assert_eq!(permissions(&path), expected);
        }
        let kind = create_private(&path).unwrap_err().kind();
        assert_eq!(kind, std::io::ErrorKind::AlreadyExists);
        std::fs::remove_file(&path).unwrap();
    }

    /// Who may do what with the file, as Windows writes it.
    #[cfg(windows)]
    fn permissions(path: &std::path::Path) -> String {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
            SDDL_REVISION_1, SE_FILE_OBJECT,
        };
        use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
        use windows::core::{HSTRING, PWSTR};
        let (mut sd, mut text) = (PSECURITY_DESCRIPTOR::default(), PWSTR::null());
        let what = DACL_SECURITY_INFORMATION;
        // SAFETY: every pointer is to a local, and what the calls allocate is
        // read before it is freed.
        unsafe {
            GetNamedSecurityInfoW(
                &HSTRING::from(path),
                SE_FILE_OBJECT,
                what,
                None,
                None,
                None,
                None,
                &mut sd,
            )
            .ok()
            .unwrap();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                sd,
                SDDL_REVISION_1,
                what,
                &mut text,
                None,
            )
            .unwrap();
            let out = text.to_string().unwrap();
            LocalFree(Some(HLOCAL(text.0.cast())));
            LocalFree(Some(HLOCAL(sd.0)));
            out
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_memory_free_is_known() {
        let (available, physical, total) = memory_status().unwrap();
        assert!(
            available > 0 && physical > 0 && physical <= total,
            "{available} {physical} {total}"
        );
    }

    #[test]
    fn only_a_session_that_ends_for_sure_runs_the_session_end() {
        assert!(session_ends(WM_ENDSESSION, 1));
        // The shutdown was cancelled: the program goes on.
        assert!(!session_ends(WM_ENDSESSION, 0));
        // Asked whether it may end (`WM_QUERYENDSESSION`): not yet.
        assert!(!session_ends(0x0011, 1));
    }

    #[test]
    fn size_messages_report_the_window_at_least_min_height_tall() {
        let size = |w: isize, h: isize| w | (h << 16);
        assert_eq!(taller_size(size(730, 200), 350), size(730, 350));
        assert_eq!(taller_size(size(730, 349), 350), size(730, 350));
        // Taller already, or nothing asked: as it is.
        assert_eq!(taller_size(size(730, 500), 350), size(730, 500));
        assert_eq!(taller_size(size(730, 200), 0), size(730, 200));
        // Minimised (0 × 0) stays minimised.
        assert_eq!(taller_size(0, 350), 0);
        // The words never spill into each other.
        assert_eq!(taller_size(size(0xffff, 1), 0x1_0000), size(0xffff, 0xffff));
    }

    #[test]
    fn rect_intersection() {
        let a = PxRect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        };
        let b = PxRect {
            x: 5,
            y: -5,
            width: 10,
            height: 10,
        };
        assert_eq!(
            a.intersect(&b),
            Some(PxRect {
                x: 5,
                y: 0,
                width: 5,
                height: 5
            })
        );
        assert!(a.contains(9, 9));
        assert!(!a.contains(10, 0));
    }
}
