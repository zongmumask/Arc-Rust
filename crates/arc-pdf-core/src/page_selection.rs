//! Page organizer selection, ported from ArcPDFKit `PageSelectionManager`.
//!
//! The set is the source of truth; `last_selected` anchors Shift-range
//! selection. Pure data only, so it can be unit-tested without GPUI.

use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageSelection {
    selected: BTreeSet<usize>,
    last_selected: Option<usize>,
}

impl PageSelection {
    pub fn new() -> Self {
        Self::default()
    }

    /// Single click: clear all other selections.
    pub fn select_single(&mut self, index: usize) {
        self.selected.clear();
        self.selected.insert(index);
        self.last_selected = Some(index);
    }

    /// Command/Control click: toggle one page.
    pub fn toggle(&mut self, index: usize) {
        if self.selected.remove(&index) {
            if self.last_selected == Some(index) {
                self.last_selected = self.selected.iter().next_back().copied();
            }
        } else {
            self.selected.insert(index);
            self.last_selected = Some(index);
        }
    }

    /// Shift click: extend from the last anchor through `index`.
    pub fn select_range(&mut self, from: usize, to: usize) {
        let (start, end) = (from.min(to), from.max(to));
        for index in start..=end {
            self.selected.insert(index);
        }
        self.last_selected = Some(to);
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.last_selected = None;
    }

    pub fn select_all(&mut self, count: usize) {
        self.selected = (0..count).collect();
        self.last_selected = count.checked_sub(1);
    }

    /// Drop indices invalidated by a delete/reorder.
    pub fn clamp(&mut self, count: usize) {
        self.selected.retain(|index| *index < count);
        if self.last_selected.is_some_and(|last| last >= count) {
            self.last_selected = self.selected.iter().next_back().copied();
        }
    }

    pub fn is_selected(&self, index: usize) -> bool {
        self.selected.contains(&index)
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }

    pub fn sorted_selected(&self) -> Vec<usize> {
        self.selected.iter().copied().collect()
    }

    pub fn last_selected(&self) -> Option<usize> {
        self.last_selected
    }

    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_toggle_range_and_clamp() {
        let mut selection = PageSelection::new();
        selection.select_single(3);
        assert_eq!(selection.sorted_selected(), vec![3]);
        selection.toggle(1);
        assert_eq!(selection.sorted_selected(), vec![1, 3]);
        assert_eq!(selection.last_selected(), Some(1));
        selection.select_range(1, 5);
        assert_eq!(selection.sorted_selected(), vec![1, 2, 3, 4, 5]);
        selection.clamp(4);
        assert_eq!(selection.sorted_selected(), vec![1, 2, 3]);
        assert_eq!(selection.last_selected(), Some(3));
        selection.clear();
        assert!(!selection.has_selection());
    }
}
