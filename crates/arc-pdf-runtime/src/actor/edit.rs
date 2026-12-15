//! Send-safe editing commands and commit snapshots for actor boundaries.
//!
//! No PDFium handle appears in this module. The worker receives snapshots,
//! applies them on its owned document, and returns snapshots or plain results.

use arc_pdf_core::{MarkupStyle, PageId, Rect, TextModel};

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

/// A text edit carries the complete before/after `TextModel` snapshots.
/// Both are immutable send-safe values (no PDFium handles), satisfying §5.9's
/// "two order-isomorphic sequences" contract across the actor boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEdit {
    pub before: TextModel,
    pub after: TextModel,
}

impl TextEdit {
    pub fn page(&self) -> PageId {
        self.before.page
    }

    /// Empty when the semantic text did not change; prevents a no-op session
    /// from registering an undo entry.
    pub fn is_empty(&self) -> bool {
        self.before.page != self.after.page
            || !self.before.is_order_isomorphic()
            || !self.after.is_order_isomorphic()
            || self.before.semantic_string() == self.after.semantic_string()
    }
}

/// A reversible edit request. `AddWatermark` commits to memory on the worker;
/// `RemoveWatermark` removes a committed watermark by its GUID; `EditText`
/// rewrites a page's text objects from a send-safe snapshot pair.
#[derive(Clone, Debug, PartialEq)]
pub enum EditCommand {
    AddWatermark(Box<WatermarkEdit>),
    RemoveWatermark(PageId, String),
    /// One logical watermark applied to several pages; undo removes the whole
    /// group, mirroring macOS `WatermarkManager.apply`.
    AddWatermarkGroup(Vec<WatermarkEdit>),
    /// One logical watermark removed from several pages. Each edit carries the
    /// full definition so redo restores it faithfully.
    RemoveWatermarkGroup(Vec<WatermarkEdit>),
    EditText(Box<TextEdit>),
}

impl EditCommand {
    /// Mirrors `PDFSession.isEmpty`: an empty GUID means no replayable work.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::AddWatermark(edit) => edit.definition.id.is_empty(),
            Self::RemoveWatermark(_, guid) => guid.is_empty(),
            Self::AddWatermarkGroup(edits) | Self::RemoveWatermarkGroup(edits) => {
                edits.is_empty() || edits.iter().any(|edit| edit.definition.id.is_empty())
            }
            Self::EditText(edit) => edit.is_empty(),
        }
    }

    /// Return the inverse command for undo/redo replay.
    pub fn inverse(&self) -> Self {
        match self {
            Self::AddWatermark(edit) => {
                Self::RemoveWatermark(edit.page, edit.definition.id.clone())
            }
            Self::RemoveWatermark(page, guid) => Self::AddWatermark(Box::new(WatermarkEdit {
                page: *page,
                definition: arc_pdf_core::WatermarkDefinition {
                    id: guid.clone(),
                    text: Some(guid.clone()),
                    ..Default::default()
                },
            })),
            Self::AddWatermarkGroup(edits) => Self::RemoveWatermarkGroup(edits.clone()),
            Self::RemoveWatermarkGroup(edits) => Self::AddWatermarkGroup(edits.clone()),
            Self::EditText(edit) => Self::EditText(Box::new(TextEdit {
                before: edit.after.clone(),
                after: edit.before.clone(),
            })),
        }
    }
}

/// Send-safe request to create one text markup annotation. Quads are page-view
/// space line boxes; the worker converts them to PDF user space.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkupEdit {
    pub page: PageId,
    pub style: MarkupStyle,
    pub quads: Vec<Rect>,
}

impl MarkupEdit {
    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }
}

/// Live state snapshot returned to the UI after a command.
#[derive(Clone, Debug, PartialEq)]
pub struct EditSnapshot {
    pub generation: u64,
    pub content_generation: arc_pdf_core::ContentGeneration,
    pub annotation_count: usize,
    pub watermark_guids: Vec<String>,
    /// Full reconstructed watermark envelopes, used by the watermark
    /// workspace's Manage list and reverse lookup.
    pub watermarks: Vec<arc_pdf_engine::WatermarkInfo>,
    /// Page id for each entry in `watermarks`, in the same order.
    pub watermark_pages: Vec<PageId>,
    /// PNG source bytes for image watermarks, parallel to `watermarks`.
    pub watermark_sources: Vec<Option<Vec<u8>>>,
    /// History availability for the per-document UndoManager, mirroring Swift's
    /// `canUndo` / `canRedo` menu validation.
    pub can_undo: bool,
    pub can_redo: bool,
}
