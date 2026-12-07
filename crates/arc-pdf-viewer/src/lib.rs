//! PDFium actor, cache policy and geometry helpers for the GPUI reader.

mod actor;
mod controller;
mod cache;
mod geometry;
mod pdfium_gate;

pub use actor::{DocumentInfo, PdfiumActor, RenderGuard, RenderScope};
pub use actor::edit::{EditCommand, EditSnapshot, MarkupEdit, TextEdit, WatermarkEdit};
pub use actor::message::LayerSnapshot;
pub use actor::session::WatermarkSession;
pub use actor::types::{SaveReport, UndoStatus};
pub use controller::PdfViewController;
pub use cache::{DecodeResult, PreviewCache, PreviewKey};
pub use geometry::{page_frame, preview_scale, strictly_visible_pages, visible_pages, BOTTOM_INSET_PT, PAGE_MARGIN_PT, TILE_SIZE_PT, PageFrame};
pub use pdfium_gate::PdfiumGate;
