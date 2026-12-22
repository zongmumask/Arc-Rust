//! PDFium actor, cache policy and geometry helpers for the GPUI reader.

use arc_pdf_model::PageId;
use arc_pdfium::{PdfiumRuntime, Raster};
use std::path::Path;

mod actor;
mod cache;
mod geometry;
mod pdfium_gate;

pub use actor::edit::{EditCommand, EditSnapshot, MarkupEdit, TextEdit, WatermarkEdit};
pub use actor::message::LayerSnapshot;
pub use actor::session::WatermarkSession;
pub use actor::types::{ActorError, SaveReport, UndoStatus};
pub use actor::{DocumentInfo, PdfiumActor, RenderGuard, RenderScope};
pub use cache::{DecodeResult, PreviewCache, PreviewKey};
pub use geometry::{
    page_frame, preview_scale, strictly_visible_pages, visible_pages, whole_page_scale, PageFrame,
    BOTTOM_INSET_PT, PAGE_MARGIN_PT, TILE_SIZE_PT,
};
pub use pdfium_gate::PdfiumGate;

/// Render one page fitted to a thumbnail box. Kept here so UI crates never
/// open PDFium documents directly; all engine access stays behind runtime.
pub fn render_thumbnail(
    path: &Path,
    page: PageId,
    target_width: u32,
    target_height: u32,
) -> Option<Raster> {
    let runtime = PdfiumRuntime::init();
    let document = runtime.open_document(path).ok()?;
    if page.0 as usize >= document.page_count() {
        return None;
    }
    let (page_width, page_height) = document.page_size(page).ok()?;
    if page_width <= 0. || page_height <= 0. {
        return None;
    }
    let scale = (target_width as f32 / page_width).min(target_height as f32 / page_height);
    document.render_page(page, scale, &|| true).ok()
}
