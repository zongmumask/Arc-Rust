//! Low-resolution whole-page preview requests.
//!
//! Previews are requested for every page intersecting the extended prefetch
//! band. The shared guard can invalidate a queued request before its PDFium
//! call starts; successful renders are stored as WebP bytes in the
//! document-scoped preview cache under a full render-parameter key.

use super::image::RasterImage;
use super::page_state::PageState;
use crate::actor::{PdfiumActor, RenderGuard};
use crate::cache::PreviewKey;
use crate::geometry::preview_scale;
use arc_pdf_core::PageId;
use gpui::{AppContext, Context, Window};
use std::collections::HashMap;

pub(super) fn request_preview<T>(
    index: usize,
    scale: f32,
    key: PreviewKey,
    actor: PdfiumActor,
    window: &mut Window,
    cx: &mut Context<T>,
    pages: &mut HashMap<usize, PageState>,
) where
    T: super::ReaderState + 'static,
{
    let state = pages.entry(index).or_default();
    if state.preview.is_some() || state.in_flight_preview {
        return;
    }
    state.in_flight_preview = true;
    let guard = RenderGuard::with_generation(true, key.generation);
    state.preview_guard = Some(guard.clone());
    let page = PageId(index as u32);
    cx.spawn_in(window, async move |this, cx| {
        let result = actor.render_page(page, scale, guard.clone()).await;
        let raster = match result {
            Ok(Ok(raster)) if guard.can_render(key.generation) => raster,
            _ => {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |reader: &mut T, _| {
                        if let Some(state) = reader.pages_mut().get_mut(&(page.0 as usize)) {
                            state.in_flight_preview = false;
                        }
                    });
                }
                return;
            }
        };
        let compressed = arc_pdf_render::encode_rgba(
            &raster.pixels,
            raster.width as u32,
            raster.height as u32,
        )
        .ok();
        let image = RasterImage::from_raster(&raster);
        if let Some(this) = this.upgrade() {
            cx.update_entity(&this, |reader: &mut T, _| {
                let state = reader.pages_mut().entry(page.0 as usize).or_default();
                state.in_flight_preview = false;
                // A generation change while rendering invalidates the guard,
                // so do not publish pixels produced for the old generation.
                if guard.can_render(key.generation) {
                    state.preview = Some(image);
                    if let Some(bytes) = compressed {
                        reader.preview_cache_mut().insert_compressed(key, bytes);
                    }
                }
            });
        }
    })
    .detach();
}

pub(super) fn decode_preview(bytes: &[u8]) -> Option<RasterImage> {
    let decoded = crate::cache::PreviewCache::decode(bytes)?;
    Some(RasterImage::from_decoded(decoded))
}

pub fn scale_for(width_pt: f32, height_pt: f32) -> f32 {
    preview_scale(arc_pdf_core::Size::new(width_pt, height_pt))
}
