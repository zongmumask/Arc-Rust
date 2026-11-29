//! Send-safe editing commands and commit snapshots for actor boundaries.
//!
//! No PDFium handle appears in this module. The worker receives snapshots,
//! applies them on its owned document, and returns snapshots or plain results.

use arc_pdf_core::PageId;

/// Snapshot of a text watermark to add, with its stable GUID.
#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkEdit {
    pub page: PageId,
    pub definition: arc_pdf_core::WatermarkDefinition,
}

impl WatermarkEdit {
    pub fn to_engine(&self) -> arc_pdf_engine::WatermarkSnapshot {
        arc_pdf_engine::WatermarkSnapshot {
            page: self.page,
            definition: self.definition.clone(),
        }
    }
}

/// A reversible edit request. `AddWatermark` commits to memory on the worker;
/// `RemoveWatermark` removes a committed watermark by its GUID.
#[derive(Clone, Debug, PartialEq)]
pub enum EditCommand {
    AddWatermark(Box<WatermarkEdit>),
    RemoveWatermark(PageId, String),
}

impl EditCommand {
    /// Mirrors `PDFSession.isEmpty`: an empty GUID means no replayable work.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::AddWatermark(edit) => edit.definition.id.is_empty(),
            Self::RemoveWatermark(_, guid) => guid.is_empty(),
        }
    }
}

/// Live state snapshot returned to the UI after a command.
#[derive(Clone, Debug, PartialEq)]
pub struct EditSnapshot {
    pub generation: u64,
    pub content_generation: arc_pdf_core::ContentGeneration,
    pub annotation_count: usize,
    pub watermark_guids: Vec<String>,
}
