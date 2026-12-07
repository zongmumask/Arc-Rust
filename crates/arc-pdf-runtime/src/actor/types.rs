//! Shared result types for the PDFium worker.

use super::edit::EditSnapshot;
use arc_pdf_core::{ContentGeneration, Size};
use arc_pdf_engine::SaveOutcome;

#[derive(Debug, Clone, thiserror::Error)]
pub enum ActorError {
    #[error("pdfium actor closed")]
    Closed,
    #[error("{0}")]
    Engine(String),
}

#[derive(Debug, Clone)]
pub struct DocumentInfo {
    pub page_count: usize,
    pub page_sizes: Vec<Size>,
    /// Content generation captured when this snapshot was produced. Render
    /// requests carry it so queued work can be dropped after an edit.
    pub generation: ContentGeneration,
}

/// Send-safe save report returned across the actor boundary.
#[derive(Debug, Clone)]
pub struct SaveReport {
    pub outcome: SaveOutcome,
    pub snapshot: EditSnapshot,
}

/// Undo/redo status after a history operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoStatus {
    pub applied: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}
