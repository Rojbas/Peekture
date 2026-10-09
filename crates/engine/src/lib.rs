//! Editing engine: undo/redo history, image operations and tool definitions.
//!
//! Everything here is UI-agnostic and operates on [`snapcraft_doc::Document`].

pub mod history;
pub mod ops;
pub mod stitch;
pub mod tools;

pub use history::History;
pub use tools::Tool;
