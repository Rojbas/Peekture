//! Editing engine: undo/redo history, image operations and tool definitions.
//!
//! Everything here is UI-agnostic and operates on [`peekture_doc::Document`].

pub mod autofill;
pub mod commands;
pub mod edges;
pub mod history;
pub mod lift;
pub mod memory;
pub mod ops;
pub mod stitch;
pub mod tools;

pub use commands::{CommandError, CommandSpec, Session};
pub use history::{History, Mark};
pub use tools::Tool;
