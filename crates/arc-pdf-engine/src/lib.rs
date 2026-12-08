//! PDFium engine: owns process-global init, raw handle lifetime, documents,
//! text extraction, annotations and reversible edits.
//!
//! Engine calls run through the process-wide serial domain in `serial.rs`.
//! The async single-writer actor lives in `arc-pdf-runtime`.

use arc_pdf_core::PageId;
use arc_pdfium_sys as sys;
use std::path::Path;
use std::sync::Once;

mod annotation;
mod annotation_edit;
mod bookmark;
mod commands;
mod document;
mod edit;
mod editor;
mod error;
mod fill_sign;
mod form;
mod layer;
mod markup;
mod ocr;
mod object_edit;
mod page;
mod page_link;
mod pages;
mod page_object;
mod save;
mod serial;
mod session;
mod text;
mod text_edit;
mod undo;
mod user_bookmarks;
mod watermark;
mod wide;

pub use annotation::{
    Annotation, AnnotationSubtype, AnnotationVectorSnapshot, AppearancePath, PathOp, Rgb,
    VectorGeometry,
};
pub use bookmark::{Bookmark, Destination};
pub use document::Document;
pub use commands::{current_document, with_current_document, WatermarkSnapshot};
pub use edit::{apply_watermark, remove_watermark};
pub use editor::{DirtyState, DocumentEditor, PendingSession, SaveOutcome};
pub use error::{EngineError, Result};
pub use fill_sign::create_fill_sign;
pub use session::{CommitData, CommitGate, CommitPayload, DeferredSession, PdfSession};
pub use undo::{Command, UndoStack};
pub use form::{FormFieldInfo, FormHandler};
pub use layer::{Layer, LayerRegistry};
pub use annotation_edit::{annotation_edit_at, create_annotation, remove_annotation};
pub use markup::{create_text_markup, remove_text_markup};
pub use object_edit::{
    create_image, flip, matrix_for_rect, object_matrix, remove_object, reorder_object, rotate,
    scaled, transform_object, translated, ImageEdit, ObjectMatrix,
};
pub use ocr::{OcrRecognizer, OcrText, OcrTextBox, OcrTextSourceKind};
pub use pages::{
    delete_page, insert_page, move_page, reorder_pages, rotate_page, set_page_rotation,
};
pub use page::{region_background_color, Page};
pub use page_link::PageLink;
pub use page_object::{PageObject, PdfMatrix};
pub use text::TextPage;
pub use text_edit::{
    apply_text_model, apply_text_model_and_generate_content, extract_text_model, paragraph_at,
    paragraph_caret_at, ParagraphSnapshot, TextEditSnapshot, TextModelCommand,
};
pub use watermark::{add_text_watermark, remove_watermarks, watermarks, WatermarkInfo};

static INIT: Once = Once::new();

/// Process-global PDFium runtime. Create once before opening documents.
pub struct PdfiumRuntime;

impl PdfiumRuntime {
    pub fn init() -> Self {
        INIT.call_once(|| {
            serial::with_pdfium(|| unsafe {
                sys::FPDF_InitLibrary();
            });
        });
        Self
    }

    pub fn open_document(&self, path: &Path) -> Result<Document> {
        serial::with_pdfium(|| document::open(path))
    }
}

/// One match from `TextPage::find`, using PDF page coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMatch {
    pub start: usize,
    pub count: usize,
    pub rect: arc_pdf_core::Rect,
}

/// Send-safe snapshot of one PDF outline node.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    pub title: String,
    pub page: Option<PageId>,
    pub destination_y: f32,
    pub children: Vec<OutlineNode>,
}

/// Send-safe snapshot of a user bookmark ("My Bookmarks" child).
#[derive(Clone, Debug, PartialEq)]
pub struct UserBookmark {
    pub title: String,
    pub page: Option<PageId>,
    pub top_y: f32,
}

/// Send-safe snapshot of a page annotation (reading-only fields).
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationSnapshot {
    pub page: PageId,
    /// Index in the page annotation array; used as a stable identity with the
    /// page id for selection and layer caching.
    pub index: usize,
    pub subtype: AnnotationSubtype,
    pub rect: arc_pdf_core::Rect,
    pub title: String,
    pub contents: String,
}

/// One text-search hit with its page and snippet.
#[derive(Clone, Debug, PartialEq)]
pub struct TextSearchHit {
    pub page: PageId,
    pub start: usize,
    pub count: usize,
    pub rect: arc_pdf_core::Rect,
    pub snippet: String,
}

pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub stride: std::os::raw::c_int,
    pub pixels: Vec<u8>,
}

struct BitmapGuard(sys::FPDF_BITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        serial::with_pdfium(|| unsafe { sys::FPDFBitmap_Destroy(self.0) })
    }
}

