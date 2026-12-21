//! PDFium engine: owns process-global init, raw handle lifetime, documents,
//! text extraction, annotations and reversible edits.
//!
//! Engine calls run through the process-wide serial domain in `serial.rs`.
//! The async single-writer actor lives in `arc-pdf-worker`.

use arc_pdf_model::PageId;
use arc_pdfium_sys as sys;
use std::path::Path;
use std::sync::Once;

mod commands;
mod editor;
mod error;
mod model;
mod save;
mod serial;
mod session;
mod undo;
mod wide;

pub(crate) use model::{bookmark, document, form, layer};

pub use arc_pdf_model::{SourceBitmap, WatermarkInfo};
pub use commands::{current_document, with_current_document, WatermarkSnapshot};
pub use editor::{DirtyState, DocumentEditor, PendingSession, SaveOutcome};
pub use error::{EngineError, Result};

pub use form::{FormFieldInfo, FormHandler};
pub use layer::{Layer, LayerRegistry};
pub use model::annotation::{
    Annotation, AnnotationSubtype, AnnotationVectorSnapshot, AppearancePath, PathOp, Rgb,
    VectorGeometry, DISPLAYABLE_ANNOTATION_SUBTYPE_MASK,
};
pub use model::bookmark::{Bookmark, Destination};
pub use model::document::Document;
pub use model::link::{link_snapshots, link_snapshots_for_pages, LinkSnapshot, LinkTarget};
pub use model::page::{region_background_color, Page};
pub use model::page_link::PageLink;
pub use model::page_object::{PageObject, PdfMatrix};
pub use model::text_page::TextPage;
pub use session::{CommitData, CommitGate, CommitPayload, DeferredSession, PdfSession};
pub use undo::{Command, UndoStack};

/// Run a closure with the raw FPDF document handle inside the serial domain.
/// Keeps raw handle access inside `pdfium` while allowing functional crates to
/// implement operations on top of it.
pub fn with_document_handle<R>(document: &Document, f: impl FnOnce(sys::FPDF_DOCUMENT) -> R) -> R {
    serial::with_pdfium(|| f(document.handle.as_ptr()))
}

pub use serial::with_pdfium;
pub use wide::{from_pdfium, to_pdfium};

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
    pub rect: arc_pdf_model::Rect,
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
            rect: arc_pdf_model::Rect::new(10.0, 20.0, 60.0, 30.0),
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
