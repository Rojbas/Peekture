//! Screen capture backend.
//!
//! Grabs every monitor plus the list of visible top-level windows in one go,
//! so the All-in-One overlay can work on a frozen snapshot of the desktop.
//! All coordinates are physical pixels in virtual-desktop space.

use image::{RgbaImage, imageops};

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

pub fn monitors() -> Result<Vec<MonitorInfo>> {
    let mut out = Vec::new();
    for m in xcap::Monitor::all()? {
        out.push(MonitorInfo {
            name: m.friendly_name().or_else(|_| m.name()).unwrap_or_default(),
            rect: PxRect {
                x: m.x()?,
                y: m.y()?,
                width: m.width()?,
                height: m.height()?,
            },
            scale: m.scale_factor().unwrap_or(1.0),
            primary: m.is_primary().unwrap_or(false),
        });
    }
    Ok(out)
}

/// Visible, non-minimized top-level windows, front-most first.
/// Windows whose title starts with `exclude_prefix` are skipped.
pub fn windows(exclude_prefix: Option<&str>) -> Vec<WindowInfo> {
    let Ok(all) = xcap::Window::all() else {
        return Vec::new();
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
    for m in xcap::Monitor::all()? {
        let info = MonitorInfo {
            name: m.friendly_name().or_else(|_| m.name()).unwrap_or_default(),
            rect: PxRect {
                x: m.x()?,
                y: m.y()?,
                width: m.width()?,
                height: m.height()?,
            },
            scale: m.scale_factor().unwrap_or(1.0),
            primary: m.is_primary().unwrap_or(false),
        };
        match m.capture_image() {
            Ok(img) => shots.push((info, img)),
            Err(e) => log::warn!("monitor {} capture failed: {e}", info.name),
        }
    }
    if shots.is_empty() {
        return Err(CaptureError::NoMonitors);
    }
    let x0 = shots.iter().map(|(m, _)| m.rect.x).min().unwrap_or(0);
    let y0 = shots.iter().map(|(m, _)| m.rect.y).min().unwrap_or(0);
    let x1 = shots
        .iter()
        .map(|(m, _)| m.rect.x + m.rect.width as i32)
        .max()
        .unwrap_or(1);
    let y1 = shots
        .iter()
        .map(|(m, _)| m.rect.y + m.rect.height as i32)
        .max()
        .unwrap_or(1);
    let bounds = PxRect {
        x: x0,
        y: y0,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    };
    let mut image = RgbaImage::from_pixel(bounds.width, bounds.height, image::Rgba([0, 0, 0, 255]));
    for (m, img) in &shots {
        imageops::replace(
            &mut image,
            img,
            (m.rect.x - x0) as i64,
            (m.rect.y - y0) as i64,
        );
    }
    Ok(DesktopShot {
        image,
        bounds,
        monitors: shots.into_iter().map(|(m, _)| m).collect(),
        windows,
        cursor,
    })
}

/// Capture one virtual-desktop rectangle (live, not from a snapshot).
/// Used for the repeated grabs of Scrolling / Panoramic capture.
pub fn capture_region(r: PxRect) -> Result<RgbaImage> {
    let mut out: Option<RgbaImage> = None;
    let mut hit = false;
    for m in xcap::Monitor::all()? {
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

/// Undoes [`make_modal`]: the owner takes input again.
pub fn end_modal(owner: isize) {
    #[cfg(windows)]
    os::end_modal(owner);
    #[cfg(not(windows))]
    let _ = owner;
}

#[cfg(windows)]
mod os {
    use windows::Win32::Foundation::{HWND, LPARAM, POINT};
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
