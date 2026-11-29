//! Compatibility exports for editor-side replay helpers.
//!
//! Commands are built from send-safe snapshots; the current document is
//! supplied by the actor through `with_current_document` during undo/redo.

pub use crate::commands::{apply_watermark, remove_watermark};
