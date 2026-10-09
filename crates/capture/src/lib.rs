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
        (x1 > x0 && y1 > y0).then(|| PxRect { x: x0, y: y0, width: (x1 - x0) as u32, height: (y1 - y0) as u32 })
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
        self.monitors.iter().find(|m| m.primary).or(self.monitors.first())
    }

    /// The monitor the cursor is on (falls back to the primary monitor).
    pub fn active_monitor(&self) -> Option<&MonitorInfo> {
        self.cursor.and_then(|(x, y)| self.monitor_at(x, y)).or_else(|| self.primary_monitor())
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
            rect: PxRect { x: m.x()?, y: m.y()?, width: m.width()?, height: m.height()? },
            scale: m.scale_factor().unwrap_or(1.0),
            primary: m.is_primary().unwrap_or(false),
        });
    }
    Ok(out)
}

/// Visible, non-minimized top-level windows, front-most first.
/// Windows whose title starts with `exclude_prefix` are skipped.
pub fn windows(exclude_prefix: Option<&str>) -> Vec<WindowInfo> {
    let Ok(all) = xcap::Window::all() else { return Vec::new() };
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
            let rect = PxRect { x: w.x().ok()?, y: w.y().ok()?, width: w.width().ok()?, height: w.height().ok()? };
            if rect.width < 8 || rect.height < 8 {
                return None;
            }
            let info = WindowInfo { title, app: w.app_name().unwrap_or_default(), rect };
            Some((w.z().unwrap_or(0), info))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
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
            rect: PxRect { x: m.x()?, y: m.y()?, width: m.width()?, height: m.height()? },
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
    let x1 = shots.iter().map(|(m, _)| m.rect.x + m.rect.width as i32).max().unwrap_or(1);
    let y1 = shots.iter().map(|(m, _)| m.rect.y + m.rect.height as i32).max().unwrap_or(1);
    let bounds = PxRect { x: x0, y: y0, width: (x1 - x0) as u32, height: (y1 - y0) as u32 };
    let mut image = RgbaImage::from_pixel(bounds.width, bounds.height, image::Rgba([0, 0, 0, 255]));
    for (m, img) in &shots {
        imageops::replace(&mut image, img, (m.rect.x - x0) as i64, (m.rect.y - y0) as i64);
    }
    Ok(DesktopShot {
        image,
        bounds,
        monitors: shots.into_iter().map(|(m, _)| m).collect(),
        windows,
        cursor,
    })
}

#[cfg(windows)]
mod os {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    pub fn init_dpi_awareness() {
        // SAFETY: plain Win32 call without pointers; failure (already set) is harmless.
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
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
        let a = PxRect { x: 0, y: 0, width: 10, height: 10 };
        let b = PxRect { x: 5, y: -5, width: 10, height: 10 };
        assert_eq!(a.intersect(&b), Some(PxRect { x: 5, y: 0, width: 5, height: 5 }));
        assert!(a.contains(9, 9));
        assert!(!a.contains(10, 0));
    }
}
