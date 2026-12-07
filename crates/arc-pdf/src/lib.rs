//! Facade for the Arc PDF reader.
//!
//! Re-exports the most commonly used APIs from the layered crates so that a
//! downstream consumer can depend on `arc-pdf` alone. For fine-grained access,
//! depend on the specific crate instead.

pub use arc_pdf_core::{
    ContentGeneration, DocumentId, MarkupStyle, MarkupSubtype, PageId, PageGeometry, Rect,
    Size, TextSelection, Vec2,
};
pub use arc_pdf_engine::{Document, DocumentEditor, PdfSession, TextPage};
pub use arc_pdf_runtime::PdfiumActor;
pub use arc_pdf_view::{PdfView, SelectionChanged, ToolKind, WorkMode};
pub use arc_pdf_ui::{PdfWindow, Save};
