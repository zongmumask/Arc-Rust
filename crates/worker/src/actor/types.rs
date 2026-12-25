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
    pub page_rotations: Vec<u8>,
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
    pub label: Option<&'static str>,
    pub impact: Option<EditImpact>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditOutcome {
    Changed { impact: EditImpact, generation: u64 },
    Unchanged { generation: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditReply<T> {
    pub value: T,
    pub outcome: EditOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingEditOutcome {
    Changed { impact: EditImpact, generation: u64 },
    Unchanged { generation: u64 },
    Failed { error: String },
}

impl PendingEditOutcome {
    pub fn is_changed(&self) -> bool {
        matches!(self, Self::Changed { .. })
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

pub use arc_pdfium::{AffectedPages, EditImpact, Scope};
