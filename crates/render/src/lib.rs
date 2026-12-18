//! GPUI-free render scheduling and caching.
//!
//! `viewport` owns geometry, `scheduler` owns priority dispatch and
//! `RenderCache` owns the tile/preview LRU. This crate deliberately has no
//! GPUI dependency so its policies can be tested in isolation.

mod cache;
mod scheduler;
mod viewport;
mod webp;

pub use cache::RenderCache;
pub use scheduler::{PriorityRenderQueue, RenderScheduler, SchedulerDecision, SubmitResult};
pub use viewport::{
    Priority, RenderFlags, RenderKey, RenderRequest, RenderRole, RequestToken, ScaleBucket,
    TileCoord, TileGrid, Viewport, PREFETCH_VERTICAL_FACTOR, TILE_SIZE_PT,
};
pub use webp::{decode_rgba, encode_rgba};

pub use arc_pdf_model::ContentGeneration;

// Tests are kept inline here because they exercise all three modules together.
#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{DocumentId, PageId, Rect};

    fn doc_page() -> (DocumentId, PageId, ContentGeneration) {
        (DocumentId(1), PageId(0), ContentGeneration(7))
    }

    #[test]
    fn prefetch_expands_vertically_only() {
        let viewport = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        let prefetch = viewport.prefetch();

        assert_eq!(prefetch.origin.x, 0.0);
        assert_eq!(prefetch.size.width, 100.0);
        assert_eq!(prefetch.origin.y, -80.0);
        assert_eq!(prefetch.size.height, 260.0);

        let page = Rect::new(0.0, 170.0, 100.0, 100.0);
        assert!(!viewport.is_visible(page));
        assert!(viewport.is_in_prefetch(page));
    }

    #[test]
    fn scale_bucket_is_quantized() {
        assert_eq!(ScaleBucket::from_scale(1.0), ScaleBucket(0));
        assert_eq!(ScaleBucket::from_scale(1.19), ScaleBucket(1));
        assert_eq!(ScaleBucket::from_scale(2.0), ScaleBucket(4));
    }

    #[test]
    fn tile_grid_clips_to_page_and_uses_ceil() {
        let viewport = Viewport::new(Rect::new(0.0, 0.0, 130.0, 130.0));
        let tiles = TileGrid::visible_tiles(Rect::new(0.0, 0.0, 200.0, 200.0), &viewport);
        assert_eq!(tiles.len(), 4);

        let size = TileGrid::pixel_size(
            Rect::new(0.0, 0.0, 100.0, 100.0),
            ScaleBucket::from_scale(2.0),
        );
        assert_eq!(size.width, 200.0);
        assert_eq!(size.height, 200.0);
    }

    #[test]
    fn scheduler_deduplicates_and_rejects_stale() {
        let (doc, page, generation) = doc_page();
        let key = RenderKey::tile(
            doc,
            page,
            TileCoord { col: 0, row: 0 },
            ScaleBucket(4),
            generation,
            RenderFlags::default(),
        );
        let mut scheduler = RenderScheduler::new();

        assert_eq!(scheduler.request(key), SchedulerDecision::Submit);
        let token = scheduler.token(&key).unwrap();
        assert_eq!(scheduler.request(key), SchedulerDecision::Duplicate);
        assert_eq!(scheduler.finish(&key, token), SchedulerDecision::Submit);
        assert_eq!(scheduler.finish(&key, token), SchedulerDecision::Stale);
        assert_eq!(scheduler.in_flight_count(), 0);
    }

    #[test]
    fn generation_change_drops_old_requests() {
        let (doc, page, generation) = doc_page();
        let old_key = RenderKey::preview(
            doc,
            page,
            ScaleBucket(4),
            generation,
            RenderFlags::default(),
        );
        let new_key = RenderKey::preview(
            doc,
            page,
            ScaleBucket(4),
            generation.next(),
            RenderFlags::default(),
        );
        let mut scheduler = RenderScheduler::new();

        assert_eq!(scheduler.request(old_key), SchedulerDecision::Submit);
        assert_eq!(scheduler.request(new_key), SchedulerDecision::Submit);
        scheduler.cancel_generation(generation);

        assert_eq!(scheduler.in_flight_count(), 1);
        assert!(scheduler.token(&new_key).is_some());
    }

    #[test]
    fn cache_evicts_lru_by_bytes() {
        let (doc, page, generation) = doc_page();
        let mut cache = RenderCache::new(100);
        let a = RenderKey::preview(
            doc,
            page,
            ScaleBucket(4),
            generation,
            RenderFlags::default(),
        );
        let flags = RenderFlags {
            night: true,
            ..Default::default()
        };
        let b = RenderKey::preview(doc, page, ScaleBucket(4), generation, flags);

        cache.insert(a, 60);
        cache.insert(b, 60);
        assert_eq!(cache.len(), 1);
        assert!(!cache.contains(&a));
        assert!(cache.contains(&b));
        assert!(cache.used_bytes() <= 100);
    }

    #[test]
    fn prefetch_bounded_clamps_document_edges() {
        let top = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        let bounded = top.prefetch_bounded(500.0);
        assert_eq!(bounded.origin.y, 0.0);
        assert_eq!(bounded.size.height, 180.0);

        let bottom = Viewport::new(Rect::new(0.0, 450.0, 100.0, 100.0));
        let bounded = bottom.prefetch_bounded(500.0);
        assert_eq!(bounded.origin.y, 370.0);
        assert_eq!(bounded.size.height, 130.0);
    }

    #[test]
    fn priority_queue_serves_visible_tile_before_prefetch() {
        let (doc, page, generation) = doc_page();
        let low = RenderKey::preview(
            doc,
            page,
            ScaleBucket(4),
            generation,
            RenderFlags::default(),
        );
        let high = RenderKey::tile(
            doc,
            page,
            TileCoord { col: 1, row: 1 },
            ScaleBucket(4),
            generation,
            RenderFlags::default(),
        );
        let mut queue = PriorityRenderQueue::new(8);
        assert_eq!(
            queue.submit(low, Priority::Prefetch).decision,
            SchedulerDecision::Submit
        );
        assert_eq!(
            queue.submit(high, Priority::VisibleTile).decision,
            SchedulerDecision::Submit
        );
        assert_eq!(queue.pop().unwrap().0, high);
        assert_eq!(queue.pop().unwrap().0, low);
    }

    #[test]
    fn priority_queue_is_bounded_and_dedupes() {
        let (doc, page, generation) = doc_page();
        let key = |col: i32| {
            RenderKey::tile(
                doc,
                page,
                TileCoord { col, row: 0 },
                ScaleBucket(4),
                generation,
                RenderFlags::default(),
            )
        };
        let mut queue = PriorityRenderQueue::new(2);
        assert_eq!(
            queue.submit(key(0), Priority::Prefetch).decision,
            SchedulerDecision::Submit
        );
        assert_eq!(
            queue.submit(key(0), Priority::VisibleTile).decision,
            SchedulerDecision::Duplicate
        );
        assert_eq!(
            queue.submit(key(1), Priority::Prefetch).decision,
            SchedulerDecision::Submit
        );
        let result = queue.submit(key(2), Priority::VisibleTile);
        assert_eq!(result.decision, SchedulerDecision::Submit);
        assert_eq!(result.evicted.len(), 1);
        assert_eq!(queue.len(), 2);
    }
}
