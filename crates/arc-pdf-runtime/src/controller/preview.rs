//! Low-resolution whole-page preview requests.
//!
//! Previews are requested for every page intersecting the fixed extended
//! prefetch band. The guard carries render identity and the latest viewport
//! snapshot so the PDFium worker can reject requests that left the band before
//! calling FPDF. WebP encoding runs on a background executor, not the UI thread.

use super::image::RasterImage;
use super::page_state::PageState;
use crate::actor::{PdfiumActor, RenderGuard, RenderScope};
use crate::cache::PreviewKey;
use arc_pdf_core::PageId;
use arc_pdf_render::{Priority, RenderKey, Viewport};
use gpui::{AppContext, Context, Window};
use std::collections::HashMap;

#[allow(clippy::too_many_arguments)]
pub(super) fn request_preview<T>(
    index: usize,
    scale: f32,
    key: PreviewKey,
    viewport: &Viewport,
    frame_rect: arc_pdf_core::Rect,
    content_height: f32,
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
    let page = PageId(index as u32);
    let in_visible = viewport.visible.intersects(frame_rect);
    let render_key = RenderKey::preview(
        key.document,
        page,
        key.bucket,
        key.generation,
        key.flags,
    );
    let guard = RenderGuard::for_preview(
        render_key,
        if in_visible { Priority::Preview } else { Priority::Prefetch },
        if in_visible {
            RenderScope::VisiblePreview
        } else {
            RenderScope::PrefetchPreview
        },
        true,
    );
    guard.set_generation(key.generation);
    guard.publish_viewport(viewport, frame_rect, content_height);
    state.preview_guard = Some(guard.clone());
    cx.spawn_in(window, async move |this, cx| {
        let result = actor.render_page(page, scale, guard.clone()).await;
        let raster = match result {
            Ok(Ok(raster)) if guard.can_render_in_region(key.generation) => raster,
            _ => {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |reader: &mut T, cx| {
                        if let Some(state) = reader.pages_mut().get_mut(&(page.0 as usize)) {
                            state.in_flight_preview = false;
                        }
                        cx.notify();
                    });
                }
                return;
            }
        };
        let image = RasterImage::from_raster(&raster);
        let compressed = cx
            .background_executor()
            .spawn(async move {
                arc_pdf_render::encode_rgba(
                    &raster.pixels,
                    raster.width as u32,
                    raster.height as u32,
                )
                .ok()
            })
            .await;
        if let Some(this) = this.upgrade() {
            cx.update_entity(&this, |reader: &mut T, cx| {
                let state = reader.pages_mut().entry(page.0 as usize).or_default();
                state.in_flight_preview = false;
                if guard.can_render_in_region(key.generation) {
                    state.preview = Some(image);
                    if let Some(bytes) = compressed {
                        reader.preview_cache_mut().insert_compressed(key, bytes);
                    }
                }
                cx.notify();
            });
        }
    })
    .detach();
}

pub(super) fn decode_preview(bytes: &[u8]) -> Option<RasterImage> {
    let decoded = crate::cache::PreviewCache::decode(bytes)?;
    Some(RasterImage::from_decoded(decoded))
}
