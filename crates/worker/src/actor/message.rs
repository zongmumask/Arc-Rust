use super::edit::{EditCommand, EditSnapshot, MarkupEdit};
use super::guard::RenderGuard;
use super::types::{ActorError, DocumentInfo, EditReply, SaveReport, UndoStatus};
use arc_pdf_model::{
    AnnotationEdit, AnnotationState, ContentGeneration, PageId, Rect, TextSelection, Vec2,
};
use arc_pdfium::{AnnotationAppearance, Raster};
use futures::channel::oneshot;
use std::path::PathBuf;

pub type Reply<T> = oneshot::Sender<Result<T, ActorError>>;

#[derive(Clone, Debug)]
pub struct LayerSnapshot {
    pub name: String,
    pub visible: bool,
    pub active: bool,
}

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
    Links {
        pages: Vec<PageId>,
        reply: Reply<Vec<arc_pdfium::LinkSnapshot>>,
    },
    CropBoxOffset {
        page: PageId,
        reply: Reply<(f32, f32)>,
    },
    ExtractText {
        page: PageId,
        reply: Reply<arc_pdf_model::TextModel>,
    },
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
    HitTestText {
        page: PageId,
        point: Vec2,
        reply: Reply<Option<usize>>,
    },
    ParagraphAt {
        page: PageId,
        point: Vec2,
        reply: Reply<Option<arc_pdf_edit::ParagraphSnapshot>>,
    },
    ExtractElements {
        page: PageId,
        reply: Reply<Vec<arc_pdf_edit::PageElement>>,
    },
    SelectText {
        page: PageId,
        start: usize,
        end: usize,
        generation: u64,
        word: bool,
        reply: Reply<Option<TextSelection>>,
    },
    CreateMarkup {
        edit: MarkupEdit,
        reply: Reply<EditReply<Option<usize>>>,
    },
    CreateAnnotation {
        edit: AnnotationEdit,
        reply: Reply<EditReply<Option<usize>>>,
    },
    CreateFillSign {
        edit: arc_pdf_model::FillSignEdit,
        reply: Reply<EditReply<Option<usize>>>,
    },
    RotatePage {
        index: usize,
        reply: Reply<EditReply<bool>>,
    },
    DeletePage {
        index: usize,
        reply: Reply<EditReply<bool>>,
    },
    MovePage {
        from: usize,
        to: usize,
        reply: Reply<EditReply<bool>>,
    },
    InsertBlankPage {
        index: usize,
        width: f32,
        height: f32,
        reply: Reply<EditReply<PagesSnapshot>>,
    },
    AppendPages {
        path: PathBuf,
        index: usize,
        reply: Reply<EditReply<(usize, PagesSnapshot)>>,
    },
    ExportPages {
        indices: Vec<usize>,
        reply: Reply<Vec<u8>>,
    },
    InsertPagesFromBytes {
        data: Vec<u8>,
        index: usize,
        expected_count: usize,
        reply: Reply<EditReply<PagesSnapshot>>,
    },
    FormFieldAt {
        page: PageId,
        point: Vec2,
        reply: Reply<Option<arc_pdfium::FormFieldInfo>>,
    },
    FormWidgets {
        page: PageId,
        reply: Reply<Vec<arc_pdfium::FormWidgetInfo>>,
    },
    SetFormFieldValue {
        page: PageId,
        point: Vec2,
        value: String,
        reply: Reply<EditReply<bool>>,
    },
    ResetFormFocus,
    RemoveAnnotation {
        page: PageId,
        index: usize,
        reply: Reply<EditReply<bool>>,
    },
    UpdateAnnotation {
        page: PageId,
        index: usize,
        state: AnnotationState,
        reply: Reply<EditReply<bool>>,
    },
    MoveInkAnnotation {
        page: PageId,
        index: usize,
        dx: f32,
        dy: f32,
        reply: Reply<EditReply<bool>>,
    },
    CreateImage {
        edit: arc_pdf_edit::ImageEdit,
        reply: Reply<EditReply<Option<usize>>>,
    },
    CreateText {
        page: PageId,
        point: Vec2,
        font_size: f32,
        reply: Reply<EditReply<(usize, arc_pdf_model::TextModel)>>,
    },
    SetObjectMatrix {
        page: PageId,
        index: usize,
        matrix: arc_pdf_edit::ObjectMatrix,
        reply: Reply<EditReply<bool>>,
    },
    RemoveObject {
        edit: arc_pdf_edit::ImageEdit,
        index: usize,
        reply: Reply<EditReply<bool>>,
    },
    ReorderObject {
        page: PageId,
        from: usize,
        to: usize,
        reply: Reply<EditReply<bool>>,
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
    BeginSession {
        command: EditCommand,
        reply: Reply<u64>,
    },
    CommitSession {
        id: u64,
        command: EditCommand,
        reply: Reply<bool>,
    },
    EndSession {
        id: u64,
        reply: Reply<()>,
    },
    Save {
        path: PathBuf,
        sessions: Vec<(u64, EditCommand)>,
        reply: Reply<SaveReport>,
    },
    Undo(Reply<UndoStatus>),
    Redo(Reply<UndoStatus>),
    EditSnapshot(Reply<EditSnapshot>),
    IsDirty(Reply<bool>),
    AnnotationSnapshotAt {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdfium::AnnotationSnapshot>>,
    },
    AnnotationStateAt {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdf_model::AnnotationState>>,
    },
    AnnotationEditAt {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdf_model::AnnotationEdit>>,
    },
    RenderAnnotation {
        page: PageId,
        index: usize,
        scale: f32,
        guard: RenderGuard,
        reply: Reply<Option<AnnotationAppearance>>,
    },
    ExtractImage {
        page: PageId,
        index: usize,
        reply: Reply<Option<Raster>>,
    },
    DetachImage {
        page: PageId,
        index: usize,
        reply: Reply<Option<usize>>,
    },
    ReattachImage {
        page: PageId,
        token: usize,
        index: usize,
        reply: Reply<()>,
    },
    AnnotationGeometry {
        page: PageId,
        index: usize,
        reply: Reply<Option<arc_pdfium::AnnotationVectorSnapshot>>,
    },
}
