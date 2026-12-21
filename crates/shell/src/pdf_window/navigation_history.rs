//! Page navigation history, ported from Arc-macOS
//! `NavigationHistoryManager` (Pods/ArcPDFKit/Classes/Models).
//!
//! One manager per document view (Rust: one per `PdfWindow`). This is page
//! navigation history — distinct from the undo/redo history in `history.rs`.
//! Entries are `(page index, offset in PDF points)`; no URL, zoom or selection
//! is stored, matching Swift `NavigationHistoryItem`.

use super::PdfWindow;
use gpui::Context;
use std::time::Instant;

/// `NavigationHistoryItem` — a page plus the vertical offset inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavigationHistoryItem {
    pub page_index: usize,
    /// Offset from the bottom of the page, in PDF points.
    pub offset: f32,
    /// Creation time. Kept for parity with Swift; currently no reader.
    pub timestamp: Instant,
}

impl NavigationHistoryItem {
    pub fn new(page_index: usize, offset: f32) -> Self {
        Self {
            page_index,
            offset,
            timestamp: Instant::now(),
        }
    }
}

/// Mirrors Swift `NavigationHistoryManager`: a back stack, a forward stack and
/// the current item. `max_history_count` bounds only the back stack; the same
/// page within 10 points replaces the current item without pushing.
pub struct NavigationHistoryManager {
    back_stack: Vec<NavigationHistoryItem>,
    forward_stack: Vec<NavigationHistoryItem>,
    current: Option<NavigationHistoryItem>,
    /// Suppresses `add_record` during a programmatic back/forward navigation,
    /// so the scroll it triggers cannot pollute the history (Swift
    /// `isNavigating`).
    is_navigating: bool,
}

const MAX_HISTORY_COUNT: usize = 50;
/// Swift `abs(current.offset - newItem.offset) > 10` merges same-page moves.
const SAME_PAGE_OFFSET_EPSILON: f32 = 10.0;

impl Default for NavigationHistoryManager {
    fn default() -> Self {
        Self::new()
    }
}

impl NavigationHistoryManager {
    pub fn new() -> Self {
        Self {
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            current: None,
            is_navigating: false,
        }
    }

    /// Seed the history with the initial reading position (Swift `PDFView`
    /// lazy `navigationHistoryManager` seeds from the current page/offset).
    pub fn seed(&mut self, page_index: usize, offset: f32) {
        if self.current.is_none() {
            self.current = Some(NavigationHistoryItem::new(page_index, offset));
        }
    }

    /// Swift `addNavigationRecord(pageIndex:offset:)`.
    pub fn add_record(&mut self, page_index: usize, offset: f32) {
        if self.is_navigating {
            return;
        }
        let new_item = NavigationHistoryItem::new(page_index, offset);
        let should_push = self.current.as_ref().is_some_and(|current| {
            current.page_index != new_item.page_index
                || (current.offset - new_item.offset).abs() > SAME_PAGE_OFFSET_EPSILON
        });
        if should_push {
            let current = self.current.take().unwrap();
            self.back_stack.push(current);
            if self.back_stack.len() > MAX_HISTORY_COUNT {
                self.back_stack.remove(0);
            }
            self.forward_stack.clear();
        }
        self.current = Some(new_item);
    }

    /// Swift `goBack()`, returns the item to navigate to.
    pub fn go_back(&mut self) -> Option<NavigationHistoryItem> {
        let item = self.back_stack.pop()?;
        self.is_navigating = true;
        if let Some(current) = self.current.take() {
            self.forward_stack.push(current);
        }
        self.current = Some(item);
        Some(item)
    }

    /// Swift `goForward()`, returns the item to navigate to.
    pub fn go_forward(&mut self) -> Option<NavigationHistoryItem> {
        let item = self.forward_stack.pop()?;
        self.is_navigating = true;
        if let Some(current) = self.current.take() {
            self.back_stack.push(current);
        }
        self.current = Some(item);
        Some(item)
    }

    /// Clear the `is_navigating` guard once the programmatic scroll has been
    /// applied. Swift uses `defer` around the whole goBack/goForward body;
    /// Rust's UI hop is async, so the caller releases it explicitly.
    pub fn end_navigation(&mut self) {
        self.is_navigating = false;
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    pub fn clear(&mut self) {
        self.back_stack.clear();
        self.forward_stack.clear();
        self.current = None;
        self.is_navigating = false;
    }
}

impl PdfWindow {
    /// Seed the history from the current reading position once the document
    /// is laid out. Mirrors Swift's lazy `navigationHistoryManager` seed.
    /// `PdfView::reading_position` measures offset from the page top, while
    /// history entries (like `go(pageIndex:offset:)`) measure from the bottom.
    pub(crate) fn seed_navigation_history(&mut self, cx: &mut Context<Self>) {
        if self.navigation_history.can_go_back() || self.navigation_history.can_go_forward() {
            return;
        }
        let (page, top_offset) = self.reader.read(cx).reading_position();
        let height = self
            .reader
            .read(cx)
            .page_size(page)
            .map(|size| size.height)
            .unwrap_or(0.0);
        self.navigation_history
            .seed(page, (height - top_offset).max(0.0));
    }

    /// Record an explicit page navigation before applying it. Mirrors Swift
    /// `PDFView.go(pageIndex:offset:)` calling `addNavigationRecord`.
    /// `offset` is measured from the page bottom (PDF points).
    pub(crate) fn record_navigation(&mut self, page: usize, offset: f32) {
        self.navigation_history.add_record(page, offset);
    }

    /// Navigate to a page, recording it in history (links, bookmarks, outline,
    /// thumbnails, AI). Programmatic back/forward use `restore_navigation`
    /// instead so they do not re-enter the stack.
    pub(crate) fn navigate_to(&mut self, page: usize, offset: f32, cx: &mut Context<Self>) {
        self.record_navigation(page, offset);
        self.reader
            .update(cx, |reader, cx| reader.go_to_page_with_offset(page, offset, cx));
    }

    /// Restore a page from a back/forward entry without re-recording it.
    fn restore_navigation(&mut self, item: NavigationHistoryItem, cx: &mut Context<Self>) {
        self.reader.update(cx, |reader, cx| {
            reader.go_to_page_with_offset(item.page_index, item.offset, cx);
        });
        self.navigation_history.end_navigation();
    }

    /// Swift `PDFView.goBack()`; returns false when there is no history (the
    /// macOS app beeps). Callers are the Go menu action and mouse side button.
    pub(crate) fn go_back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.navigation_history.go_back() else {
            return false;
        };
        self.restore_navigation(item, cx);
        cx.notify();
        true
    }

    pub(crate) fn go_forward(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.navigation_history.go_forward() else {
            return false;
        };
        self.restore_navigation(item, cx);
        cx.notify();
        true
    }

    pub(crate) fn can_go_back(&self) -> bool {
        self.navigation_history.can_go_back()
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        self.navigation_history.can_go_forward()
    }

    /// Plain page turns (Go menu Previous/Next/First/Last) do NOT write
    /// history, matching Swift `goPrePage/goNextPage/goFirstPage/goLastPage`
    /// which bypass `go(pageIndex:offset:)`.
    pub(crate) fn previous_page(&mut self, cx: &mut Context<Self>) {
        let page = self.reader.read(cx).current_page();
        if page > 0 {
            self.reader
                .update(cx, |reader, cx| reader.go_to_page(page - 1, cx));
        }
    }

    pub(crate) fn next_page(&mut self, cx: &mut Context<Self>) {
        let reader = self.reader.read(cx);
        let page = reader.current_page();
        let count = reader.page_count();
        if page + 1 < count {
            self.reader
                .update(cx, |reader, cx| reader.go_to_page(page + 1, cx));
        }
    }

    pub(crate) fn first_page(&mut self, cx: &mut Context<Self>) {
        self.reader
            .update(cx, |reader, cx| reader.go_to_page(0, cx));
    }

    pub(crate) fn last_page(&mut self, cx: &mut Context<Self>) {
        let count = self.reader.read(cx).page_count();
        if count > 0 {
            self.reader
                .update(cx, |reader, cx| reader.go_to_page(count - 1, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_page_small_move_does_not_push() {
        let mut history = NavigationHistoryManager::new();
        history.seed(0, 0.0);
        history.add_record(0, 4.0);
        assert!(!history.can_go_back());
    }

    #[test]
    fn different_page_pushes_and_forward_is_cleared() {
        let mut history = NavigationHistoryManager::new();
        history.seed(0, 0.0);
        history.add_record(1, 0.0);
        assert!(history.can_go_back());
        let item = history.go_back().unwrap();
        assert_eq!(item.page_index, 0);
        assert!(history.can_go_forward());
        // Real navigation releases the guard after restoring the scroll.
        history.end_navigation();
        history.add_record(2, 0.0);
        assert!(!history.can_go_forward());
    }

    #[test]
    fn navigating_guard_suppresses_records() {
        let mut history = NavigationHistoryManager::new();
        history.seed(0, 0.0);
        history.add_record(1, 0.0);
        history.go_back();
        history.add_record(9, 0.0);
        assert_eq!(history.go_forward().unwrap().page_index, 1);
    }

    #[test]
    fn back_stack_is_bounded() {
        let mut history = NavigationHistoryManager::new();
        history.seed(0, 0.0);
        for page in 1..=60 {
            history.add_record(page, 0.0);
        }
        for _ in 0..50 {
            assert!(history.go_back().is_some());
        }
        assert!(!history.can_go_back());
    }
}
