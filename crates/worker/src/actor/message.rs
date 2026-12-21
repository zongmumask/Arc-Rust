//! Request messages accepted by the PDFium worker thread.

use super::edit::{EditCommand, EditSnapshot, MarkupEdit};
use super::guard::RenderGuard;
use super::types::{ActorError, DocumentInfo, SaveReport, UndoStatus};
use arc_pdf_model::{
    AnnotationEdit, AnnotationState, ContentGeneration, PageId, Rect, TextSelection, Vec2,
};
use arc_pdfium::Raster;
use futures::channel::oneshot;
use std::path::PathBuf;

pub type Reply<T> = oneshot::Sender<Result<T, ActorError>>;

/// Send-safe layer row for the UI.
#[derive(Clone, Debug)]
pub struct LayerSnapshot {
    pub name: String,
    pub visible: bool,
    pub active: bool,
}

/// Send-safe snapshot returned after a page-structure edit. Carries the fresh
/// generation so the UI can invalidate queued renders and reload the pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PagesSnapshot {
    pub page_count: usize,
    pub generation: u64,
    pub content_generation: ContentGeneration,
    pub can_undo: bool,
    pub can_redo: bool,
}

pub enum Request {
    Open {
        path: PathBuf,
        reply: Reply<DocumentInfo>,
    },
    Metadata(Reply<DocumentInfo>),
    Outline(Reply<Vec<arc_pdfium::OutlineNode>>),
    UserBookmarks(Reply<Vec<arc_pdfium::UserBookmark>>),
    ToggleUserBookmark {
        page: usize,
        title: String,
        top_y: f32,
        reply: Reply<bool>,
    },
    Layers(Reply<Vec<LayerSnapshot>>),
    SetLayerVisible {
        index: usize,
        visible: bool,
        reply: Reply<()>,
    },
    Annotations(Reply<Vec<arc_pdfium::AnnotationSnapshot>>),
    /// Clickable links (web links + /Link annotations) on the requested pages.
    /// The UI asks only for pages in the prefetch band: web-link detection
    /// loads each page's text layer and must not scan the whole document.
    Links {
        pages: Vec<PageId>,
        reply: Reply<Vec<arc_pdfium::LinkSnapshot>>,
    },
    /// Snapshot a page's text objects as an immutable, send-safe model. Used
    /// by the UI before opening a text-edit session (§5.9 async font metrics).
    ExtractText {
        page: PageId,
        reply: Reply<arc_pdf_model::TextModel>,
    },
    /// Per-keystroke text write-back: apply an edited model to the page,
    /// regenerate its content stream, register one reversible `EditTextAction`
    /// (`before` → `after`) like macOS `ParagraphMutation.commit`, mark the page
    /// dirty and return the new generation snapshot so the UI can repaint.
    PreviewText {
        page: PageId,
        before: arc_pdf_model::TextModel,
        after: arc_pdf_model::TextModel,
        reply: Reply<EditSnapshot>,
    },
    Search {
        query: String,
        reply: Reply<Vec<arc_pdf_search::TextSearchHit>>,
    },
    /// Character index at a page-view point (top-left origin, PDF points).
    HitTestText {
        page: PageId,
        point: Vec2,
        reply: Reply<Option<usize>>,
    },
    /// Editable paragraph containing a top-left page point, with top-left bounds.
    ParagraphAt {
        page: PageId,
        point: Vec2,
        reply: Reply<Option<arc_pdf_edit::ParagraphSnapshot>>,
    },
    /// All editable page elements for the Edit-mode hover/session detector.
    ExtractElements {
        page: PageId,
        reply: Reply<Vec<arc_pdf_edit::PageElement>>,
    },
    /// Immutable text selection snapshot between two character indices.
    SelectText {
        page: PageId,
        start: usize,
        end: usize,
        generation: u64,
        /// Double-click expands the hit character to its containing word.
        word: bool,
        reply: Reply<Option<TextSelection>>,
    },
    /// Create a markup annotation and register its symmetric undo pair.
    CreateMarkup {
        edit: MarkupEdit,
        reply: Reply<Option<usize>>,
    },
    /// Create a drawing annotation (ink, shape, note or sticker).
    CreateAnnotation {
        edit: AnnotationEdit,
        reply: Reply<Option<usize>>,
    },
    /// Create a Fill & Sign block (FreeText, text stamp or drawn signature).
    CreateFillSign {
        edit: arc_pdf_model::FillSignEdit,
        reply: Reply<Option<usize>>,
    },
    /// Rotate one page clockwise and register a symmetric undo pair.
    RotatePage {
        index: usize,
        reply: Reply<bool>,
    },
    /// Delete one page, retaining a single-page backup for undo.
    DeletePage {
        index: usize,
        reply: Reply<bool>,
    },
    /// Move one page to a new position; remaining pages shift.
    MovePage {
        from: usize,
        to: usize,
        reply: Reply<bool>,
    },
    /// Insert a blank page of the given PDF-point size at `index`.
    InsertBlankPage {
        index: usize,
        width: f32,
        height: f32,
        reply: Reply<PagesSnapshot>,
    },
    /// Import every page of `path` at `index`; the reply also carries how many
    /// pages were inserted so the UI can select the new range.
    AppendPages {
        path: PathBuf,
        index: usize,
        reply: Reply<(usize, PagesSnapshot)>,
    },
    /// Export the selected pages as one in-memory PDF. Read-only, so no undo
    /// command is registered.
    ExportPages {
        indices: Vec<usize>,
        reply: Reply<Vec<u8>>,
    },
    /// Insert pages from a clipboard/backup PDF at `index`. `expected_count`
    /// keeps undo/redo replay symmetric by validating the imported page count.
    InsertPagesFromBytes {
        data: Vec<u8>,
        index: usize,
        expected_count: usize,
        reply: Reply<PagesSnapshot>,
    },
    /// Widget under a page-view point, with value and editor rectangle.
    FormFieldAt {
        page: PageId,
        point: Vec2,
        reply: Reply<Option<arc_pdfium::FormFieldInfo>>,
    },
    /// Write a complete widget value and regenerate its appearance.
    SetFormFieldValue {
        page: PageId,
        point: Vec2,
        value: String,
        reply: Reply<bool>,
    },
    /// Flush an uncommitted form edit before switching tools or pages.
    ResetFormFocus,
    /// Remove an annotation, snapshotting it first so the eraser is undoable.
    RemoveAnnotation {
        page: PageId,
        index: usize,
        reply: Reply<bool>,
    },
    /// Write an edited annotation state and register a symmetric undo pair.
    UpdateAnnotation {
        page: PageId,
        index: usize,
        state: AnnotationState,
        reply: Reply<bool>,
    },
    /// Translate an ink annotation by a page-space delta (top-left origin,
    /// PDF points) and register a symmetric undo pair.
    MoveInkAnnotation {
        page: PageId,
        index: usize,
        dx: f32,
        dy: f32,
        reply: Reply<bool>,
    },
    /// Insert an image content object (Edit mode).
    CreateImage {
        edit: arc_pdf_edit::ImageEdit,
        reply: Reply<Option<usize>>,
    },
    /// Insert an empty text object and return a model that includes its empty
    /// run, so typing can write into it through the normal EditText session.
    CreateText {
        page: PageId,
        point: Vec2,
        font_size: f32,
        reply: Reply<(usize, arc_pdf_model::TextModel)>,
    },
    /// Replace one page object's matrix, with its previous matrix retained.
    SetObjectMatrix {
        page: PageId,
        index: usize,
        matrix: arc_pdf_edit::ObjectMatrix,
        reply: Reply<bool>,
    },
    /// Remove one page object, retaining enough state to recreate it.
    RemoveObject {
        edit: arc_pdf_edit::ImageEdit,
        index: usize,
        reply: Reply<bool>,
    },
    /// Move one page object to another z-order index.
    ReorderObject {
        page: PageId,
        from: usize,
        to: usize,
        reply: Reply<bool>,
    },
    RenderPage {
        page: PageId,
        scale: f32,
        guard: RenderGuard,
        reply: Reply<Raster>,
    },
    RenderRegion {
        page: PageId,
        rect: Rect,
        scale: f32,
        guard: RenderGuard,
        reply: Reply<Option<Raster>>,
    },
    /// Register an active snapshot-only session; returns its slot id.
    BeginSession {
        command: EditCommand,
        reply: Reply<u64>,
    },
    /// Commit one session through the four-phase protocol on the worker.
    CommitSession {
        id: u64,
        command: EditCommand,
        reply: Reply<bool>,
    },
    EndSession {
        id: u64,
        reply: Reply<()>,
    },
    /// Single write entry: capture, commit, flush, atomic save.
    Save {
        path: PathBuf,
        sessions: Vec<(u64, EditCommand)>,
        reply: Reply<SaveReport>,
    },
    Undo(Reply<UndoStatus>),
    Redo(Reply<UndoStatus>),
    EditSnapshot(Reply<EditSnapshot>),
    /// Query whether the in-memory document has unsaved changes.
    IsDirty(Reply<bool>),
    /// Read one annotation's snapshot after an incremental edit, so the view
    /// can refresh only that annotation instead of reloading them all.
    AnnotationSnapshotAt {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdfium::AnnotationSnapshot>>,
    },
    /// Read a full annotation state so inspectors can edit one field without
    /// clearing the others.
    AnnotationStateAt {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdf_model::AnnotationState>>,
    },
    /// Read an annotation's editable snapshot (ink points in page top-left
    /// coordinates) for live drag previews.
    AnnotationEditAt {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdf_model::AnnotationEdit>>,
    },
    /// Render a committed annotation's appearance stream into a send-safe
    /// raster for the L3 annotation layer.
    RenderAnnotation {
        page: PageId,
        index: usize,
        scale: f32,
        guard: RenderGuard,
        reply: Reply<Option<Raster>>,
    },
    /// Extract a page image object's rendered bitmap as a send-safe raster.
    /// Used for the floating image during Edit-mode drag (Swift extractedImage).
    ExtractImage {
        page: PageId,
        index: usize,
        reply: Reply<Option<Raster>>,
    },
    /// Detach an image object (remove without destroying) for the drag
    /// overlay. Keep the token on the actor until ReattachImage.
    DetachImage {
        page: PageId,
        index: usize,
        reply: Reply<Option<usize>>,
    },
    /// Reattach a detached image object at its original index.
    ReattachImage {
        page: PageId,
        token: usize,
        index: usize,
        reply: Reply<()>,
    },
    /// Snapshot the vector presentation geometry for one annotation. The
    /// result is immutable and crosses back to the UI thread only as values.
    AnnotationGeometry {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdfium::AnnotationVectorSnapshot>>,
    },
}
