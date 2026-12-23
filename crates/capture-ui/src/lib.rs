//! Peekture's capture flow: the Capture Window, the selection overlay, the
//! countdown, scrolling and panoramic capture, and the desktop eyedropper.
//!
//! It hands a finished capture to its caller ([`capture::Captured`]) and
//! never writes the Library: that is the Editor's alone.

pub mod capture;
mod capture_stitch;

// Paths the moved code uses (`crate::theme::…`).
use peekture_ui_common::{dropdown, eyedropper, icons, roadmap, settings, theme};
