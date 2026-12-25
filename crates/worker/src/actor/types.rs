use super::edit::EditSnapshot;
use arc_pdf_model::{ContentGeneration, Size};
use arc_pdfium::SaveOutcome;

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
    pub generation: ContentGeneration,
}

#[derive(Debug, Clone)]
pub struct SaveReport {
    pub outcome: SaveOutcome,
    pub snapshot: EditSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoStatus {
    pub applied: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub generation: u64,
}
