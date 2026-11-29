//! Shared cancellation flag used by preview and tile render requests.
//!
//! The UI flips the flag when a page/tile leaves its visibility band; the PDFium
//! engine evaluates it immediately before calling FPDF, which is the critical
//! guard for stale work queued behind slow serial renders.

use arc_pdf_core::ContentGeneration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Clone, Debug, Default)]
pub struct RenderGuard {
    valid: Arc<AtomicBool>,
    version: Arc<AtomicU64>,
}

impl RenderGuard {
    pub fn new(valid: bool) -> Self {
        Self {
            valid: Arc::new(AtomicBool::new(valid)),
            version: Arc::new(AtomicU64::new(0)),
        }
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

    /// Visible and unchanged since the request was enqueued.
    pub fn can_render(&self, current: ContentGeneration) -> bool {
        self.valid() && self.generation() == current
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
}
