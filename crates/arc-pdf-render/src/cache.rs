use crate::viewport::RenderKey;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
struct CacheEntry {
    bytes: usize,
    last_used: u64,
}

/// Simple byte-budgeted LRU. Stores accounting only; raster bytes live in the
/// caller (engine/UI bridge) in this minimal phase.
pub struct RenderCache {
    budget: usize,
    used: usize,
    clock: u64,
    entries: HashMap<RenderKey, CacheEntry>,
}

impl RenderCache {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            clock: 0,
            entries: HashMap::new(),
        }
    }

    pub fn contains(&self, key: &RenderKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn insert(&mut self, key: RenderKey, bytes: usize) {
        self.clock += 1;
        if let Some(old) = self.entries.remove(&key) {
            self.used = self.used.saturating_sub(old.bytes);
        }
        self.entries.insert(
            key,
            CacheEntry {
                bytes,
                last_used: self.clock,
            },
        );
        self.used += bytes;
        self.evict_to_budget();
    }

    pub fn touch(&mut self, key: &RenderKey) {
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_used = self.clock;
        }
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

    fn evict_to_budget(&mut self) {
        while self.used > self.budget {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| *key);
            let Some(key) = oldest else { break };
            if let Some(entry) = self.entries.remove(&key) {
                self.used = self.used.saturating_sub(entry.bytes);
            }
        }
    }
}

