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
mod page_element;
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
pub use commands::{
    apply_watermark_group, current_document, remove_watermark_group, with_current_document,
    WatermarkSnapshot,
};
pub use edit::{apply_watermark, remove_watermark};
pub use editor::{DirtyState, DocumentEditor, PendingSession, SaveOutcome};
pub use error::{EngineError, Result};
pub use fill_sign::{create_fill_sign, render_typed_signature};
pub use session::{CommitData, CommitGate, CommitPayload, DeferredSession, PdfSession};
pub use undo::{Command, UndoStack};
pub use form::{FormFieldInfo, FormHandler};
pub use layer::{Layer, LayerRegistry};
pub use annotation_edit::{
    annotation_edit_at, annotation_state_at, create_annotation, move_ink_annotation,
    remove_annotation, update_annotation,
};
pub use markup::{create_text_markup, remove_text_markup};
pub use object_edit::{
    create_image, create_text, flip, matrix_for_rect, object_matrix, remove_object, reorder_object,
    rotate, scaled, transform_object, translated, ImageEdit, ObjectMatrix,
};
pub use ocr::{OcrRecognizer, OcrText, OcrTextBox, OcrTextSourceKind};
pub use pages::{
    append_pages_from_path, delete_page, delete_pages, export_pages, insert_blank_page,
    insert_page, insert_pages_from_bytes, move_page, reorder_pages, rotate_page,
    set_page_rotation,
};
pub use page::{region_background_color, Page};
pub use page_element::{element_at, extract_page_elements, PageElement, PageElementKind};
pub use page_link::PageLink;
pub use page_object::{PageObject, PdfMatrix};
pub use text::TextPage;
pub use text_edit::{
    apply_text_model, apply_text_model_and_generate_content, extract_text_model, paragraph_at,
    paragraph_caret_at, paragraphs_in, ParagraphSnapshot, TextEditSnapshot, TextModelCommand,
};
pub use watermark::{
    add_text_watermark, add_watermark, remove_watermark_by_guid, remove_watermarks,
    watermark_image, watermark_image_png, watermarks, SourceBitmap, WatermarkInfo,
};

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
    /// PDF `/M` value, formatted by the UI like macOS `String.getFormattedDate`.
    pub pdf_date: String,
    /// Text covered by `/QuadPoints`, used by the annotation list's markup row.
    pub markup_text: String,
    pub color: (f32, f32, f32),
    pub alpha: f32,
    pub fill_color: Option<(f32, f32, f32)>,
    pub fill_alpha: f32,
    pub border_width: f32,
    pub name: String,
    pub date_format: String,
    pub quads: Vec<[f32; 8]>,
    pub shape_type: String,
    /// Shape icon selector resolved the same way as Swift `resolvedShapeType`:
    /// circle / rectangle / line / arrow.
    pub resolved_shape_type: String,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_snapshot_carries_typed_inspector_fields() {
        let snapshot = AnnotationSnapshot {
            page: PageId(2),
            index: 4,
            subtype: AnnotationSubtype::Square,
            rect: arc_pdf_core::Rect::new(10.0, 20.0, 60.0, 30.0),
            title: "Author".into(),
            contents: "Shape".into(),
            pdf_date: "D:20260101120000Z".into(),
            markup_text: String::new(),
            color: (0.2, 0.4, 0.6),
            alpha: 0.8,
            fill_color: Some((0.1, 0.2, 0.3)),
            fill_alpha: 0.4,
            border_width: 2.5,
            name: "rect-1".into(),
            date_format: "D:YYYYMMDD".into(),
            quads: vec![[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]],
            shape_type: "Rectangle".into(),
            resolved_shape_type: "rectangle".into(),
        };

        assert_eq!(snapshot.index, 4);
        assert_eq!(snapshot.fill_color, Some((0.1, 0.2, 0.3)));
        assert_eq!(snapshot.quads.len(), 1);
        assert_eq!(snapshot.shape_type, "Rectangle");
    }
}

