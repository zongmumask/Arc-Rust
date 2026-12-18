//! Shared request state used by preview and tile renders.
//!
//! A guard carries three independent things:
//! * cancellation (`valid`) and content generation,
//! * render identity (document/page/role/tile/scale bucket/flags) and priority,
//! * the latest published thread-safe viewport snapshot for its page.
//!
//! The UI publishes viewport changes; the PDFium worker only reads atomics and
//! this snapshot. It never touches GPUI state. `can_render_in_region` is the
//! second checkpoint, evaluated immediately before an FPDF call.

use arc_pdf_model::{ContentGeneration, DocumentId, PageId, Rect};
use arc_pdf_render::{Priority, RenderKey, ScaleBucket, Viewport};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::Mutex;

/// Which band a request belongs to. This decides the region re-check at the
/// second checkpoint. `TilePrefetch` exists for the explicitly bounded tile
/// prefetch strategy and is never implied by preview prefetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderScope {
    VisibleTile,
    TilePrefetch,
    VisiblePreview,
    PrefetchPreview,
    Thumbnail,
}

#[derive(Clone, Copy, Debug)]
struct RenderIdentity {
    key: RenderKey,
    priority: Priority,
    scope: RenderScope,
    tile_rect: Option<Rect>,
}

#[derive(Clone, Copy, Debug, Default)]
struct RegionState {
    visible: Rect,
    prefetch: Rect,
    page_rect: Rect,
    has_viewport: bool,
}

#[derive(Clone, Debug)]
pub struct RenderGuard {
    valid: Arc<AtomicBool>,
    version: Arc<AtomicU64>,
    identity: Arc<RenderIdentity>,
    region: Arc<Mutex<RegionState>>,
}

impl Default for RenderGuard {
    fn default() -> Self {
        Self::new(true)
    }
}

impl RenderGuard {
    /// Legacy constructor for requests without viewport semantics (thumbnails,
    /// tests). Prefer `for_preview` / `for_tile` on reader paths.
    pub fn new(valid: bool) -> Self {
        let key = RenderKey::preview(
            DocumentId(0),
            PageId(0),
            ScaleBucket(0),
            ContentGeneration::default(),
            Default::default(),
        );
        Self::with_identity(
            valid,
            RenderIdentity {
                key,
                priority: Priority::Thumbnail,
                scope: RenderScope::Thumbnail,
                tile_rect: None,
            },
        )
    }

    fn with_identity(valid: bool, identity: RenderIdentity) -> Self {
        Self {
            valid: Arc::new(AtomicBool::new(valid)),
            version: Arc::new(AtomicU64::new(0)),
            identity: Arc::new(identity),
            region: Arc::new(Mutex::new(RegionState::default())),
        }
    }

    pub fn for_preview(
        key: RenderKey,
        priority: Priority,
        scope: RenderScope,
        valid: bool,
    ) -> Self {
        Self::with_identity(
            valid,
            RenderIdentity {
                key,
                priority,
                scope,
                tile_rect: None,
            },
        )
    }

    pub fn for_tile(
        key: RenderKey,
        tile_rect: Rect,
        priority: Priority,
        scope: RenderScope,
        valid: bool,
    ) -> Self {
        Self::with_identity(
            valid,
            RenderIdentity {
                key,
                priority,
                scope,
                tile_rect: Some(tile_rect),
            },
        )
    }

    /// Snapshot the content generation this request participates in.
    pub fn with_generation(valid: bool, generation: ContentGeneration) -> Self {
        let guard = Self::new(valid);
        guard.set_generation(generation);
        guard
    }

    pub fn set_generation(&self, generation: ContentGeneration) {
        self.version.store(generation.0, Ordering::SeqCst);
    }

    pub fn generation(&self) -> ContentGeneration {
        ContentGeneration(self.version.load(Ordering::SeqCst))
    }

    /// Render key with the live generation applied (the stored key may have been
    /// built before a `set_generation` call).
    pub fn key(&self) -> RenderKey {
        let mut key = self.identity.key;
        key.generation = self.generation();
        key
    }

    pub fn priority(&self) -> Priority {
        self.identity.priority
    }

    pub fn scope(&self) -> RenderScope {
        self.identity.scope
    }

    /// Publish the most recent viewport for this request. Called on the UI
    /// thread; the worker only reads the resulting snapshot.
    pub fn publish_viewport(&self, viewport: &Viewport, page_rect: Rect, content_height: f32) {
        let mut state = self
            .region
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.visible = viewport.visible;
        state.prefetch = viewport.prefetch_bounded(content_height);
        state.page_rect = page_rect;
        state.has_viewport = true;
    }

    /// Visible and unchanged since the request was enqueued.
    pub fn can_render(&self, current: ContentGeneration) -> bool {
        self.valid() && self.generation() == current
    }

    /// Second checkpoint: identity, generation and the published region must
    /// all still match. Without a published viewport this degrades to the
    /// generation check, preserving behaviour for non-reader callers.
    pub fn can_render_in_region(&self, current: ContentGeneration) -> bool {
        if !self.can_render(current) {
            return false;
        }
        let state = self
            .region
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.has_viewport {
            return true;
        }
        let band = match self.identity.scope {
            RenderScope::VisibleTile | RenderScope::VisiblePreview => state.visible,
            RenderScope::TilePrefetch | RenderScope::PrefetchPreview => state.prefetch,
            RenderScope::Thumbnail => return true,
        };
        if !band.intersects(state.page_rect) {
            return false;
        }
        match self.identity.tile_rect {
            Some(tile_rect) => band.intersects(tile_rect),
            None => true,
        }
    }

    /// Visibility re-check across a generation boundary after the worker has
    /// already started a request.
    pub fn matches(&self, visible: bool, current: ContentGeneration) -> bool {
        self.can_render(current) && visible
    }

    pub fn set(&self, valid: bool) {
        self.valid.store(valid, Ordering::SeqCst);
    }

    pub fn valid(&self) -> bool {
        self.valid.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_change_invalidates_cached_request() {
        let guard = RenderGuard::with_generation(true, ContentGeneration(3));
        assert!(guard.can_render(ContentGeneration(3)));
        guard.set_generation(ContentGeneration(4));
        assert!(!guard.can_render(ContentGeneration(3)));
        guard.set(false);
        assert!(!guard.can_render(ContentGeneration(4)));
    }

    #[test]
    fn viewport_snapshot_drops_requests_outside_their_band() {
        let generation = ContentGeneration(2);
        let key = RenderKey::preview(
            DocumentId(1),
            PageId(0),
            ScaleBucket(2),
            generation,
            Default::default(),
        );
        let guard =
            RenderGuard::for_preview(key, Priority::Prefetch, RenderScope::PrefetchPreview, true);
        guard.set_generation(generation);
        let viewport = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        guard.publish_viewport(&viewport, Rect::new(0.0, 0.0, 100.0, 100.0), 1000.0);
        assert!(guard.can_render_in_region(generation));

        guard.publish_viewport(
            &Viewport::new(Rect::new(0.0, 600.0, 100.0, 100.0)),
            Rect::new(0.0, 0.0, 100.0, 100.0),
            1000.0,
        );
        assert!(!guard.can_render_in_region(generation));
        assert!(guard.can_render(generation));
    }

    #[test]
    fn tile_scope_uses_strict_visible_band() {
        let generation = ContentGeneration(1);
        let tile_rect = Rect::new(0.0, 200.0, 128.0, 128.0);
        let key = RenderKey::tile(
            DocumentId(1),
            PageId(0),
            arc_pdf_render::TileCoord { col: 0, row: 1 },
            ScaleBucket(2),
            generation,
            Default::default(),
        );
        let guard = RenderGuard::for_tile(
            key,
            tile_rect,
            Priority::VisibleTile,
            RenderScope::VisibleTile,
            true,
        );
        guard.set_generation(generation);
        let viewport = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        guard.publish_viewport(&viewport, Rect::new(0.0, 0.0, 100.0, 400.0), 400.0);
        assert!(!guard.can_render_in_region(generation));

        let viewport = Viewport::new(Rect::new(0.0, 180.0, 100.0, 100.0));
        guard.publish_viewport(&viewport, Rect::new(0.0, 0.0, 100.0, 400.0), 400.0);
        assert!(guard.can_render_in_region(generation));
    }

    #[test]
    fn annotation_guard_rejects_rects_scrolled_out_of_view() {
        let generation = ContentGeneration(1);
        let annot_rect = Rect::new(10.0, 250.0, 40.0, 20.0);
        let key = RenderKey {
            document: DocumentId(1),
            page: PageId(0),
            role: arc_pdf_render::RenderRole::Annotation,
            tile: Some(arc_pdf_render::TileCoord { col: 0, row: -1 }),
            bucket: ScaleBucket(2),
            generation,
            flags: arc_pdf_render::RenderFlags::default(),
        };
        let guard = RenderGuard::for_tile(
            key,
            annot_rect,
            Priority::VisibleTile,
            RenderScope::VisiblePreview,
            true,
        );
        guard.set_generation(generation);
        let page_rect = Rect::new(0.0, 0.0, 100.0, 400.0);
        guard.publish_viewport(
            &Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0)),
            page_rect,
            400.0,
        );
        assert!(!guard.can_render_in_region(generation));

        guard.publish_viewport(
            &Viewport::new(Rect::new(0.0, 240.0, 100.0, 100.0)),
            page_rect,
            400.0,
        );
        assert!(guard.can_render_in_region(generation));
    }
}
