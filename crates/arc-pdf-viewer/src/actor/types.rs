//! Shared result types for the PDFium worker.

use super::edit::EditSnapshot;
use arc_pdf_core::{ContentGeneration, Size};
use arc_pdf_engine::SaveOutcome;

#[derive(Debug, Clone)]
pub enum ActorError {
    Closed,
    Engine(String),
}

impl std::fmt::Display for ActorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => write!(f, "pdfium actor closed"),
            Self::Engine(message) => write!(f, "{message}"),
        }
    }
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
