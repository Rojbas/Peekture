//! SnapCraft's egui user interface.
//!
//! A thin layer over the engine crates: everything that changes a document
//! goes through `snapcraft-engine`, everything that draws one goes through
//! `snapcraft-render`.

mod app;
pub mod capture;
mod capture_stitch;
pub mod editor;
pub mod icons;
mod library_view;
pub mod multi_select;
pub mod ocr_ui;
mod recovery;
pub mod roadmap;
pub mod settings;
pub mod theme;

pub use app::{
    AppEvent, Caller, CommandEntry, ControlReply, ControlRequest, SnapCraftApp, catalogue,
};
pub use settings::{CaptureMode, Paths, Settings};

/// Application icon pixels (RGBA, `size`×`size`).
pub fn app_icon_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    (snapcraft_render::app_icon(size).into_raw(), size, size)
}
