//! Peekture's egui user interface.
//!
//! A thin layer over the engine crates: everything that changes a document
//! goes through `peekture-engine`, everything that draws one goes through
//! `peekture-render`.

mod app;
mod dates;
pub mod editor;
mod library_view;
pub mod multi_select;
mod ocr_card;
pub mod ocr_ui;
mod recovery;
mod redact_panel;
pub mod thumbs;
mod updates;

pub use app::{
    AppEvent, Caller, CaptureLink, CommandEntry, ControlReply, ControlRequest, PeektureApp,
    catalogue, hold_back_maximize,
};
pub use peekture_capture_ui::capture;
pub use peekture_ui_common::{
    AppIcon, CaptureMode, Paths, Settings, app_icon_rgba, dropdown, icons, roadmap, settings, theme,
};
pub use updates::install::finish as finish_update;
