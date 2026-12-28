//! What Peekture's Editor and Capture programs share: the theme and our own
//! widgets, the icons, the settings and data folder, the eyedropper's
//! hand-over, and the single-instance link with its wire format.
//!
//! Nothing here knows about the Editor or the capture flow; both build on it.

pub mod dropdown;
pub mod eyedropper;
pub mod icons;
pub mod inbox;
pub mod instance;
pub mod logs;
pub mod roadmap;
pub mod settings;
pub mod theme;
pub mod wire;

pub use settings::{CaptureMode, Paths, Settings};

pub use peekture_render::AppIcon;

/// A program's icon pixels (RGBA, `size`×`size`).
pub fn app_icon_rgba(icon: AppIcon, size: u32) -> (Vec<u8>, u32, u32) {
    (peekture_render::app_icon(icon, size).into_raw(), size, size)
}
