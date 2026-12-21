//! `PageView`: one visible page's preview and high-resolution tiles.
//!
//! Mirrors ArcPDF-macOS `PageView`: a low-res full-page preview appears first,
//! then 128pt tiles for the strict visible region are rendered on the PDFium
//! actor. The tile map is dropped with this entity when the page leaves the
//! prefetch band, which bounds tile memory to nearby pages.

use arc_pdf_engine::Raster;
use arc_pdf_model::{ContentGeneration, DocumentId, PageId, Rect, Size as PdfSize};
use arc_pdf_render::{
    Priority, RenderFlags, RenderKey, ScaleBucket, TileCoord, TileGrid, Viewport,
};
use arc_pdf_worker::{PdfiumActor, RenderGuard, RenderScope, TILE_SIZE_PT};
use gpui::{AppContext, Context, RenderImage, Window};
use std::collections::HashMap;
use std::sync::Arc;

fn render_log(msg: impl std::fmt::Display) {
    use std::io::Write;
    const PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.codebuddy/render-mem-debug.log"
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(PATH)
    {
        let _ = writeln!(f, "{}", msg);
        let _ = f.flush();
    }
}

#[derive(Clone, Debug)]
pub struct RasterImage(pub Arc<RenderImage>);

/// Tile identity includes the quantised scale and content generation. Without
/// them, a zoom or edit can leave a lower-resolution or stale tile above the
/// fresh preview (the Swift app's page-only-cache defect, §8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub col: i32,
    pub row: i32,
    pub bucket: ScaleBucket,
    pub generation: ContentGeneration,
}

#[derive(Clone, Debug)]
pub struct TileImage {
    pub image: Arc<RenderImage>,
    pub rect: Rect,
}

pub fn image_from_raster(raster: &Raster) -> Arc<RenderImage> {
    let row_bytes = raster.width * 4;
    let mut bytes = vec![0u8; raster.width * raster.height * 4];
    for y in 0..raster.height {
        let src = y * raster.stride as usize;
        let dst = y * row_bytes;
        let count = (raster.stride as usize).min(row_bytes);
        bytes[dst..dst + count].copy_from_slice(&raster.pixels[src..src + count]);
    }
    render_image_from_bgra(raster.width as u32, raster.height as u32, bytes)
}

pub(crate) fn image_from_rgba(width: u32, height: u32, mut bytes: Vec<u8>) -> Arc<RenderImage> {
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    render_image_from_bgra(width, height, bytes)
}

/// GPUI's atlas uploads these bytes as BGRA8; `RgbaImage` is only used as a
/// byte container, matching GPUI's own image decoders.
fn render_image_from_bgra(width: u32, height: u32, bytes: Vec<u8>) -> Arc<RenderImage> {
    let image = image::RgbaImage::from_raw(width, height, bytes).expect("raster buffer size");
    Arc::new(RenderImage::new(vec![image::Frame::new(image)]))
}

pub struct PageView {
    index: usize,
    size_pt: PdfSize,
    preview: Option<RasterImage>,
    preview_generation: Option<ContentGeneration>,
    /// Exact scale (f32 bits) of the raster currently on screen. Used to tell
    /// whether a zoom needs a fresh render; the old raster stays as stand-in.
    preview_scale_bits: Option<u32>,
    preview_guard: Option<RenderGuard>,
    /// Generation of the currently in-flight preview, used to reject a stale
    /// task's completion from clearing a newer request's state.
    preview_in_flight_generation: Option<ContentGeneration>,
    preview_in_flight_scale_bits: Option<u32>,
    tiles: HashMap<TileKey, TileImage>,
    tile_guards: HashMap<TileKey, RenderGuard>,
    tile_generations: HashMap<TileKey, ContentGeneration>,
    /// Last rendered resolution and a small LRU of complete older buckets.
    /// During a zoom, a complete older bucket stays on screen until the new
    /// bucket has all visible cells, matching CATiledLayer's visual behaviour.
    last_bucket: Option<ScaleBucket>,
    stale_buckets: Vec<ScaleBucket>,
    in_flight_preview: bool,
}

const MAX_STALE_BUCKETS: usize = 4;

impl PageView {
    pub fn new(index: usize, size_pt: PdfSize, cx: &mut Context<Self>) -> Self {
        let _ = cx;
        Self {
            index,
            size_pt,
            preview: None,
            preview_generation: None,
            preview_scale_bits: None,
            preview_guard: None,
            preview_in_flight_generation: None,
            preview_in_flight_scale_bits: None,
            tiles: HashMap::new(),
            tile_guards: HashMap::new(),
            tile_generations: HashMap::new(),
            last_bucket: None,
            stale_buckets: Vec::new(),
            in_flight_preview: false,
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn size_pt(&self) -> PdfSize {
        self.size_pt
    }

    pub fn preview(&self) -> Option<&RasterImage> {
        self.preview.as_ref()
    }

    /// Whether the page already has (or is rendering) a raster at this exact
    /// scale. Drives pdfcraft-style re-render: a different zoom requests a new
    /// raster while the old one stays as stand-in.
    pub(crate) fn has_preview_at_scale(&self, scale_bits: u32) -> bool {
        (self.preview_scale_bits == Some(scale_bits) && self.preview.is_some())
            || (self.in_flight_preview && self.preview_in_flight_scale_bits == Some(scale_bits))
    }

    pub fn tiles(&self) -> impl Iterator<Item = (&TileKey, &TileImage)> {
        self.tiles.iter()
    }

    /// Publish a preview decoded from the document-scoped cache. Returns true
    /// when this page had no other preview or in-flight request.
    pub fn publish_cached_preview(
        &mut self,
        image: Arc<RenderImage>,
        generation: ContentGeneration,
    ) -> bool {
        if self.preview.is_some() || self.in_flight_preview {
            return false;
        }
        self.preview = Some(RasterImage(image));
        self.preview_generation = Some(generation);
        true
    }

    /// Mark a preview request as in flight and install its visibility guard.
    /// Returns false if the page already has pixels or a pending request at
    /// the same exact scale. A different scale (zoom changed) starts a new
    /// request while the existing raster stays on screen as the stand-in,
    /// mirroring pdfcraft's `TextureStore` behaviour: never blank the view.
    pub fn begin_preview(
        &mut self,
        guard: RenderGuard,
        generation: ContentGeneration,
        scale_bits: u32,
    ) -> bool {
        if self.preview_scale_bits == Some(scale_bits) && self.preview.is_some() {
            return false;
        }
        if self.in_flight_preview && self.preview_in_flight_scale_bits == Some(scale_bits) {
            return false;
        }
        // A zoom changed the requested raster. Cancel the previous request so
        // its worker slot is released and its late completion is rejected.
        if let Some(old) = self.preview_guard.take() {
            old.set(false);
        }
        self.in_flight_preview = true;
        self.preview_guard = Some(guard);
        self.preview_in_flight_generation = Some(generation);
        self.preview_in_flight_scale_bits = Some(scale_bits);
        true
    }

    /// Finish a preview request on the UI thread. A task from an older
    /// generation cannot clear the state of a newer in-flight request.
    pub fn finish_preview(
        &mut self,
        image: Option<Arc<RenderImage>>,
        generation: ContentGeneration,
        scale_bits: u32,
    ) {
        // Zoom requests at the same generation are distinct revisions. A late
        // completion from an older scale must not clear the newer request.
        if self.preview_in_flight_generation != Some(generation)
            || self.preview_in_flight_scale_bits != Some(scale_bits)
        {
            return;
        }
        self.preview_guard = None;
        self.preview_in_flight_generation = None;
        self.preview_in_flight_scale_bits = None;
        self.in_flight_preview = false;
        if let Some(image) = image {
            self.preview = Some(RasterImage(image));
            self.preview_generation = Some(generation);
            self.preview_scale_bits = Some(scale_bits);
        }
        // On failure the previous raster stays as the stand-in; never blank.
    }

    fn page_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size_pt.width, self.size_pt.height)
    }

    fn has_complete_tiles(
        &self,
        local_visible: &Viewport,
        bucket: ScaleBucket,
        generation: ContentGeneration,
    ) -> bool {
        TileGrid::visible_tiles(self.page_rect(), local_visible)
            .into_iter()
            .all(|(coord, _)| {
                self.tiles.contains_key(&TileKey {
                    col: coord.col,
                    row: coord.row,
                    bucket,
                    generation,
                })
            })
    }

    fn remember_stale_bucket(
        &mut self,
        bucket: ScaleBucket,
        local_visible: &Viewport,
        generation: ContentGeneration,
    ) {
        if !self.has_complete_tiles(local_visible, bucket, generation) {
            return;
        }
        self.stale_buckets.retain(|saved| *saved != bucket);
        if self.stale_buckets.len() == MAX_STALE_BUCKETS {
            self.stale_buckets.remove(0);
        }
        self.stale_buckets.push(bucket);
        log::debug!(
            "[Render][Zoom] page={} stale bucket {} remembered; buckets={:?}",
            self.index,
            bucket.0,
            self.stale_buckets.iter().map(|b| b.0).collect::<Vec<_>>()
        );
    }

    /// Bucket to paint while the current bucket is still incomplete.
    /// Returns `None` when the current bucket is complete or no complete
    /// fallback exists.
    pub fn fallback_bucket(
        &self,
        local_visible: &Viewport,
        current: ScaleBucket,
        generation: ContentGeneration,
    ) -> Option<ScaleBucket> {
        if self.has_complete_tiles(local_visible, current, generation) {
            return None;
        }
        self.stale_buckets
            .iter()
            .rev()
            .copied()
            .find(|bucket| self.has_complete_tiles(local_visible, *bucket, generation))
    }

    /// Request high-res tiles intersecting the strict visible region.
    /// `local_visible` is in this page's coordinate space (points).
    #[allow(clippy::too_many_arguments)]
    pub fn request_tiles(
        &mut self,
        local_visible: Viewport,
        zoom: f32,
        generation: ContentGeneration,
        document_id: DocumentId,
        actor: &PdfiumActor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Match Swift: target scale includes backing ratio, and bucketizing
        // prevents zoom jitter from invalidating the cache on every frame.
        // Match macOS CATiledLayer: tile scale is CTM scale, i.e. device
        // backing scale multiplied by the document zoom. Preview scale is
        // independent and stays at Constants.previewScale.
        let device_scale = window.scale_factor();
        let tile_scale = zoom * device_scale;
        let bucket = ScaleBucket::from_scale(tile_scale);
        let scale = bucket.scale();
        if let Some(old) = self.last_bucket.filter(|old| *old != bucket) {
            self.remember_stale_bucket(old, &local_visible, generation);
        }
        self.stale_buckets.retain(|saved| *saved != bucket);
        self.last_bucket = Some(bucket);
        let page_rect = Rect::new(0.0, 0.0, self.size_pt.width, self.size_pt.height);
        let page_id = PageId(self.index as u32);
        let candidates = TileGrid::visible_tiles(page_rect, &local_visible);
        log::debug!(
            "[Render] tile candidates page: {} count: {} zoom: {} device: {} tile_scale: {} bucket: {} scale: {}",
            self.index,
            candidates.len(),
            zoom,
            device_scale,
            tile_scale,
            bucket.0,
            scale
        );
        let mut requests = Vec::new();
        for (coord, rect) in candidates {
            let key = TileKey {
                col: coord.col,
                row: coord.row,
                bucket,
                generation,
            };
            if self.tiles.contains_key(&key) || self.tile_guards.contains_key(&key) {
                continue;
            }
            let render_key = RenderKey::tile(
                document_id,
                page_id,
                TileCoord {
                    col: coord.col,
                    row: coord.row,
                },
                bucket,
                generation,
                RenderFlags::default(),
            );
            let guard = RenderGuard::for_tile(
                render_key,
                rect,
                Priority::VisibleTile,
                RenderScope::VisibleTile,
                true,
            );
            guard.set_generation(generation);
            guard.publish_viewport(&local_visible, page_rect, self.size_pt.height);
            self.tile_guards.insert(key, guard.clone());
            requests.push((key, rect, guard));
        }
        for (key, rect, guard) in requests {
            log::debug!(
                "[Render] submit tile page: {} col: {} row: {} rect: ({:.1}, {:.1}, {:.1}, {:.1}) scale: {}",
                self.index, key.col, key.row, rect.origin.x, rect.origin.y, rect.size.width, rect.size.height, scale
            );
            render_log(format!(
                "[tile+ ] page={} col={} row={} bucket={} scale={:.3} rect=({:.1},{:.1},{:.1},{:.1})",
                self.index,
                key.col,
                key.row,
                key.bucket.0,
                scale,
                rect.origin.x,
                rect.origin.y,
                rect.size.width,
                rect.size.height
            ));
            let actor = actor.clone();
            let future = cx.spawn(async move |this, cx| {
                let result = actor
                    .render_region(page_id, rect, scale, guard.clone())
                    .await;
                let raster_mb = result
                    .as_ref()
                    .ok()
                    .and_then(|inner| inner.as_ref().ok())
                    .and_then(|raster| raster.as_ref())
                    .map(|raster| raster.pixels.len() as f64 / 1_048_576.0)
                    .unwrap_or(0.0);
                let image = match result {
                    Ok(Ok(Some(raster))) if guard.can_render_in_region(generation) => {
                        Some(TileImage {
                            image: image_from_raster(&raster),
                            rect,
                        })
                    }
                    _ => None,
                };
                render_log(format!(
                    "[tile   ] page={} col={} row={} bucket={} rgba_MB={:.2} valid={}",
                    page_id.0,
                    key.col,
                    key.row,
                    key.bucket.0,
                    raster_mb,
                    image.is_some()
                ));
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |page: &mut Self, cx| {
                        page.tile_guards.remove(&key);
                        if let Some(image) = image {
                            log::debug!(
                                "[Render][Tile] ready page={} col={} row={} bucket={} scale={} gen={:?}",
                                page.index,
                                key.col,
                                key.row,
                                key.bucket.0,
                                scale,
                                generation
                            );
                            page.tiles.insert(key, image);
                            page.tile_generations.insert(key, generation);
                        }
                        cx.notify();
                    });
                }
            });
            window.spawn(cx, async move |_| future.await).detach();
        }
    }

    /// Invalidate queued work when regions leave their visibility band.
    pub fn update_visibility(&mut self, in_prefetch: bool, local_visible: Option<Viewport>) {
        if let Some(guard) = &self.preview_guard {
            guard.set(in_prefetch);
        }
        for (key, guard) in &self.tile_guards {
            let cell = Rect::new(
                key.col as f32 * TILE_SIZE_PT,
                key.row as f32 * TILE_SIZE_PT,
                TILE_SIZE_PT,
                TILE_SIZE_PT,
            );
            guard.set(local_visible.is_some_and(|viewport| viewport.visible.intersects(cell)));
        }
    }

    /// Publish the latest local viewport snapshot to in-flight guards. The
    /// PDFium worker reads this snapshot instead of any GPUI state.
    pub fn publish_viewport(&self, _in_prefetch: bool, local_visible: Option<Viewport>) {
        let viewport =
            local_visible.unwrap_or_else(|| Viewport::new(Rect::new(0.0, 0.0, 0.0, 0.0)));
        let page_rect = Rect::new(0.0, 0.0, self.size_pt.width, self.size_pt.height);
        if let Some(guard) = &self.preview_guard {
            guard.publish_viewport(&viewport, page_rect, self.size_pt.height);
        }
        for guard in self.tile_guards.values() {
            guard.publish_viewport(&viewport, page_rect, self.size_pt.height);
        }
    }

    pub fn drop_guards(&mut self) {
        self.preview_guard = None;
        self.preview_in_flight_generation = None;
        self.tile_guards.clear();
        self.tile_generations.clear();
        self.last_bucket = None;
        self.stale_buckets.clear();
    }

    /// Re-key retained pixels to a new content generation after an in-place
    /// text write-back. Unlike `invalidate_generation`, this keeps the preview
    /// and every tile on screen: macOS only redraws the tiles intersecting the
    /// reflowed paragraph. In-flight guards were issued for the old generation
    /// and are dropped so the viewport pass can re-request only what changed.
    pub fn rekey_generation(&mut self, generation: ContentGeneration) {
        if self.preview.is_some() {
            self.preview_generation = Some(generation);
        }
        self.preview_guard = None;
        self.preview_in_flight_generation = None;
        self.preview_in_flight_scale_bits = None;
        self.in_flight_preview = false;

        let tiles = std::mem::take(&mut self.tiles);
        self.tiles = tiles
            .into_iter()
            .map(|(key, image)| (TileKey { generation, ..key }, image))
            .collect();
        self.tile_generations = self.tiles.keys().map(|key| (*key, generation)).collect();
        self.tile_guards.clear();
    }

    /// Re-key to a new generation but drop the full-page preview. Used when a
    /// page object moved: the retained preview still shows the object at its
    /// previous position, so keeping it (even re-keyed) would flash that stale
    /// image until tiles repaint. A fresh preview is re-rendered from the
    /// updated page.
    pub fn rekey_generation_without_preview(&mut self, generation: ContentGeneration) {
        self.preview = None;
        self.preview_generation = None;
        self.preview_scale_bits = None;
        self.preview_guard = None;
        self.preview_in_flight_generation = None;
        self.preview_in_flight_scale_bits = None;
        self.in_flight_preview = false;
        let tiles = std::mem::take(&mut self.tiles);
        self.tiles = tiles
            .into_iter()
            .map(|(key, image)| (TileKey { generation, ..key }, image))
            .collect();
        self.tile_generations = self.tiles.keys().map(|key| (*key, generation)).collect();
        self.tile_guards.clear();
    }

    /// Drop only the cached tiles whose cell intersects `rect` (top-left page
    /// space, points). The full-page preview and all unrelated tiles stay
    /// visible while the dirty tiles are re-rendered, matching macOS
    /// `PageView.invalidateContentViewRect`.
    pub fn invalidate_region(&mut self, rect: Rect) {
        let stale: Vec<TileKey> = self
            .tiles
            .keys()
            .filter(|key| {
                let cell = Rect::new(
                    key.col as f32 * TILE_SIZE_PT,
                    key.row as f32 * TILE_SIZE_PT,
                    TILE_SIZE_PT,
                    TILE_SIZE_PT,
                );
                cell.intersects(rect)
            })
            .copied()
            .collect();
        for key in stale {
            self.tiles.remove(&key);
            self.tile_generations.remove(&key);
            self.tile_guards.remove(&key);
        }
    }

    /// Drop cached pixels produced by an older content generation.
    pub fn invalidate_generation(&mut self, current: ContentGeneration) {
        if self
            .preview_generation
            .is_some_and(|generation| generation != current)
        {
            self.preview = None;
            self.preview_generation = None;
            self.preview_scale_bits = None;
            self.preview_guard = None;
            self.preview_in_flight_generation = None;
            self.preview_in_flight_scale_bits = None;
            self.in_flight_preview = false;
        }
        let stale: Vec<TileKey> = self
            .tile_generations
            .iter()
            .filter(|(_, generation)| **generation != current)
            .map(|(key, _)| *key)
            .collect();
        for key in stale {
            self.tiles.remove(&key);
            self.tile_generations.remove(&key);
            self.tile_guards.remove(&key);
        }
        self.last_bucket = None;
        self.stale_buckets.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_from_rgba_converts_to_bgra_for_gpui() {
        let image = image_from_rgba(1, 1, vec![0x11, 0x22, 0x33, 0xFF]);
        assert_eq!(
            image.as_bytes(0).expect("frame bytes"),
            &[0x33, 0x22, 0x11, 0xFF]
        );
    }

    #[test]
    fn generation_mismatch_drops_stale_pixels() {
        // Generation-aware invalidation is pure state bookkeeping; construct
        // the minimal fields directly to avoid needing a GPUI window.
        let mut view = PageView {
            index: 0,
            size_pt: PdfSize::new(100.0, 100.0),
            preview: None,
            preview_generation: Some(ContentGeneration(2)),
            preview_scale_bits: None,
            preview_guard: Some(RenderGuard::with_generation(true, ContentGeneration(2))),
            preview_in_flight_generation: Some(ContentGeneration(2)),
            preview_in_flight_scale_bits: None,
            tiles: HashMap::new(),
            tile_guards: HashMap::new(),
            tile_generations: HashMap::new(),
            last_bucket: None,
            stale_buckets: Vec::new(),
            in_flight_preview: true,
        };
        view.invalidate_generation(ContentGeneration(3));
        assert!(view.preview.is_none());
        assert!(view.preview_generation.is_none());
        assert!(!view.in_flight_preview);
        assert!(view.preview_guard.is_none());
        assert!(view.preview_in_flight_generation.is_none());
    }

    #[test]
    fn text_edit_rekeys_pixels_and_invalidates_only_dirty_tiles() {
        let mut view = PageView {
            index: 0,
            size_pt: PdfSize::new(256.0, 256.0),
            preview: Some(RasterImage(image_from_rgba(
                1,
                1,
                vec![0x11, 0x22, 0x33, 0xFF],
            ))),
            preview_generation: Some(ContentGeneration(1)),
            preview_scale_bits: Some(2.0f32.to_bits()),
            preview_guard: None,
            preview_in_flight_generation: None,
            preview_in_flight_scale_bits: None,
            tiles: HashMap::new(),
            tile_guards: HashMap::new(),
            tile_generations: HashMap::new(),
            last_bucket: None,
            stale_buckets: Vec::new(),
            in_flight_preview: false,
        };
        let bucket = ScaleBucket::from_scale(1.0);
        for col in 0..2 {
            let key = TileKey {
                col,
                row: 0,
                bucket,
                generation: ContentGeneration(1),
            };
            view.tiles.insert(
                key,
                TileImage {
                    image: image_from_rgba(1, 1, vec![0x44, 0x55, 0x66, 0xFF]),
                    rect: Rect::new(0.0, 0.0, TILE_SIZE_PT, TILE_SIZE_PT),
                },
            );
            view.tile_generations.insert(key, ContentGeneration(1));
        }

        view.rekey_generation(ContentGeneration(2));
        assert_eq!(view.preview_generation, Some(ContentGeneration(2)));
        assert!(view
            .tiles
            .keys()
            .all(|key| key.generation == ContentGeneration(2)));

        view.invalidate_region(Rect::new(0.0, 0.0, TILE_SIZE_PT, TILE_SIZE_PT));
        assert_eq!(view.tiles.len(), 1);
        assert!(view.tiles.keys().all(|key| key.col == 1));
        assert!(view.preview.is_some(), "preview must stay as a fallback");
    }

    #[test]
    fn stale_scale_completion_does_not_clear_newer_request() {
        let mut view = PageView {
            index: 0,
            size_pt: PdfSize::new(100.0, 100.0),
            preview: None,
            preview_generation: None,
            preview_scale_bits: None,
            preview_guard: None,
            preview_in_flight_generation: None,
            preview_in_flight_scale_bits: None,
            tiles: HashMap::new(),
            tile_guards: HashMap::new(),
            tile_generations: HashMap::new(),
            last_bucket: None,
            stale_buckets: Vec::new(),
            in_flight_preview: false,
        };
        assert!(view.begin_preview(
            RenderGuard::new(true),
            ContentGeneration(1),
            1.0f32.to_bits()
        ));
        assert!(view.begin_preview(
            RenderGuard::new(true),
            ContentGeneration(1),
            2.0f32.to_bits()
        ));
        view.finish_preview(None, ContentGeneration(1), 1.0f32.to_bits());
        assert!(view.in_flight_preview);
        assert_eq!(view.preview_in_flight_scale_bits, Some(2.0f32.to_bits()));
        view.finish_preview(None, ContentGeneration(1), 2.0f32.to_bits());
        assert!(!view.in_flight_preview);
    }

    #[test]
    fn stale_preview_completion_does_not_clear_newer_request() {
        let mut view = PageView {
            index: 0,
            size_pt: PdfSize::new(100.0, 100.0),
            preview: None,
            preview_generation: None,
            preview_scale_bits: None,
            preview_guard: Some(RenderGuard::with_generation(true, ContentGeneration(4))),
            preview_in_flight_generation: Some(ContentGeneration(4)),
            preview_in_flight_scale_bits: Some(2.0f32.to_bits()),
            tiles: HashMap::new(),
            tile_guards: HashMap::new(),
            tile_generations: HashMap::new(),
            last_bucket: None,
            stale_buckets: Vec::new(),
            in_flight_preview: true,
        };
        view.finish_preview(None, ContentGeneration(3), 2.0f32.to_bits());
        assert!(view.in_flight_preview);
        assert_eq!(
            view.preview_in_flight_generation,
            Some(ContentGeneration(4))
        );
        view.finish_preview(None, ContentGeneration(4), 2.0f32.to_bits());
        assert!(!view.in_flight_preview);
        assert!(view.preview_in_flight_generation.is_none());
    }
}
