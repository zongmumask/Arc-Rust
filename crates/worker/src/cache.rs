use arc_pdf_model::{ContentGeneration, DocumentId, PageId};
use arc_pdf_render::{decode_rgba, encode_rgba, RenderFlags, ScaleBucket};
use std::collections::HashMap;
use std::time::Instant;

pub const PREVIEW_CACHE_BUDGET: usize = 1000 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct DecodeResult {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PreviewKey {
    pub document: DocumentId,
    pub page: PageId,
    pub bucket: ScaleBucket,
    pub scale_bits: u32,
    pub flags: RenderFlags,
    pub generation: ContentGeneration,
}

impl PreviewKey {
    pub fn new(
        document: DocumentId,
        page: PageId,
        bucket: ScaleBucket,
        flags: RenderFlags,
        generation: ContentGeneration,
    ) -> Self {
        Self {
            document,
            page,
            bucket,
            scale_bits: 0,
            flags,
            generation,
        }
    }

    pub fn exact(
        document: DocumentId,
        page: PageId,
        scale: f32,
        flags: RenderFlags,
        generation: ContentGeneration,
    ) -> Self {
        Self {
            document,
            page,
            bucket: ScaleBucket::from_scale(scale),
            scale_bits: scale.to_bits(),
            flags,
            generation,
        }
    }
}

#[derive(Default)]
pub struct PreviewCache {
    entries: HashMap<PreviewKey, (Vec<u8>, Instant)>,
    used: usize,
    budget: usize,
}

impl PreviewCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            used: 0,
            budget: PREVIEW_CACHE_BUDGET,
        }
    }

    pub fn with_budget(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            used: 0,
            budget,
        }
    }

    pub fn insert_rgba(&mut self, key: PreviewKey, pixels: &[u8], width: u32, height: u32) -> bool {
        let Ok(encoded) = encode_rgba(pixels, width, height) else {
            return false;
        };
        self.insert_compressed(key, encoded);
        true
    }

    pub fn insert_compressed(&mut self, key: PreviewKey, bytes: Vec<u8>) {
        if let Some((old, _)) = self.entries.remove(&key) {
            self.used = self.used.saturating_sub(old.len());
        }
        self.used += bytes.len();
        self.entries.insert(key, (bytes, Instant::now()));
        while self.used > self.budget && self.evict_oldest() {}
    }

    pub fn compressed(&mut self, key: &PreviewKey) -> Option<&[u8]> {
        let now = Instant::now();
        let entry = self.entries.get_mut(key)?;
        entry.1 = now;
        Some(entry.0.as_slice())
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        while self.used > self.budget && self.evict_oldest() {}
    }

    pub fn on_memory_pressure(&mut self) {
        self.set_budget(self.budget / 2);
    }

    pub fn decode(page_bytes: &[u8]) -> Option<DecodeResult> {
        let (width, height, pixels) = decode_rgba(page_bytes).ok()?;
        Some(DecodeResult {
            width,
            height,
            pixels,
        })
    }

    pub fn remove(&mut self, key: &PreviewKey) {
        if let Some((old, _)) = self.entries.remove(key) {
            self.used = self.used.saturating_sub(old.len());
        }
    }

    pub fn remove_page(&mut self, page: PageId) {
        let keys: Vec<PreviewKey> = self
            .entries
            .keys()
            .filter(|key| key.page == page)
            .copied()
            .collect();
        for key in keys {
            self.remove(&key);
        }
    }

    pub fn retain_generation(&mut self, current: ContentGeneration) {
        let stale: Vec<PreviewKey> = self
            .entries
            .keys()
            .filter(|key| key.generation != current)
            .copied()
            .collect();
        for key in stale {
            self.remove(&key);
        }
    }

    pub fn rekey_generation(&mut self, from: ContentGeneration, to: ContentGeneration) {
        if from == to {
            return;
        }
        let entries = std::mem::take(&mut self.entries);
        for (mut key, value) in entries {
            if key.generation == from {
                key.generation = to;
            }
            self.entries.insert(key, value);
        }
    }

    pub fn rekey_generation_except_page(
        &mut self,
        from: ContentGeneration,
        to: ContentGeneration,
        dirty_page: PageId,
    ) {
        if from == to {
            return;
        }
        let entries = std::mem::take(&mut self.entries);
        for (mut key, value) in entries {
            if key.page == dirty_page {
                // Drop: the page will re-render a preview from the new content.
                self.used = self.used.saturating_sub(value.0.len());
                continue;
            }
            if key.generation == from {
                key.generation = to;
            }
            self.entries.insert(key, value);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.used = 0;
    }

    pub fn used_bytes(&self) -> usize {
        self.used
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_oldest(&mut self) -> bool {
        let oldest = self
            .entries
            .iter()
            .min_by_key(|(_, (_, timestamp))| *timestamp)
            .map(|(key, _)| *key);
        let Some(key) = oldest else { return false };
        self.remove(&key);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(page: u32, bucket: i16, generation: u64) -> PreviewKey {
        PreviewKey::new(
            DocumentId(1),
            PageId(page),
            ScaleBucket(bucket),
            RenderFlags::default(),
            ContentGeneration(generation),
        )
    }

    fn fake_webp(size: usize) -> Vec<u8> {
        vec![0x55; size]
    }

    #[test]
    fn evicts_one_oldest_entry_when_over_budget() {
        let mut cache = PreviewCache::with_budget(10);
        cache.insert_compressed(key(0, 0, 0), fake_webp(6));
        cache.insert_compressed(key(1, 0, 0), fake_webp(6));
        assert!(!cache.compressed(&key(0, 0, 0)).is_some());
        assert!(cache.compressed(&key(1, 0, 0)).is_some());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.used_bytes(), 6);
    }

    #[test]
    fn replacing_entry_adjusts_accounting() {
        let mut cache = PreviewCache::with_budget(20);
        cache.insert_compressed(key(0, 0, 0), fake_webp(8));
        cache.insert_compressed(key(0, 0, 0), fake_webp(4));
        assert_eq!(cache.used_bytes(), 4);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn clear_drops_all_bytes() {
        let mut cache = PreviewCache::with_budget(20);
        cache.insert_compressed(key(0, 0, 0), fake_webp(8));
        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.used_bytes(), 0);
    }

    #[test]
    fn distinct_render_parameters_are_distinct_entries() {
        let mut cache = PreviewCache::new();
        cache.insert_compressed(key(0, 2, 1), fake_webp(4));
        assert!(cache.compressed(&key(0, 2, 1)).is_some());
        assert!(cache.compressed(&key(0, 3, 1)).is_none());
        assert!(cache.compressed(&key(0, 2, 2)).is_none());
        assert!(cache.compressed(&key(1, 2, 1)).is_none());

        let mut night = key(0, 2, 1);
        night.flags.night = true;
        assert!(cache.compressed(&night).is_none());
    }

    #[test]
    fn generation_and_page_removal_drop_only_matching_entries() {
        let mut cache = PreviewCache::new();
        cache.insert_compressed(key(0, 0, 1), fake_webp(4));
        cache.insert_compressed(key(1, 0, 2), fake_webp(4));
        cache.retain_generation(ContentGeneration(2));
        assert!(cache.compressed(&key(0, 0, 1)).is_none());
        assert!(cache.compressed(&key(1, 0, 2)).is_some());

        cache.remove_page(PageId(1));
        assert!(cache.is_empty());
        assert_eq!(cache.used_bytes(), 0);
    }

    #[test]
    fn rekey_generation_keeps_preview_bytes() {
        let mut cache = PreviewCache::new();
        cache.insert_compressed(key(0, 0, 1), fake_webp(4));
        cache.rekey_generation(ContentGeneration(1), ContentGeneration(2));
        assert!(cache.compressed(&key(0, 0, 1)).is_none());
        assert!(cache.compressed(&key(0, 0, 2)).is_some());
        assert_eq!(cache.used_bytes(), 4);
    }
}
