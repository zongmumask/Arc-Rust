use std::collections::HashMap;

use arc_pdf_model::{Rect, TextModel, Vec2 as PageVec2};

use super::{TEXT_HIT_TOLERANCE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextIndexFallbackReason {
    RotatedPage,
    Empty,
    NonIsomorphic,
    DegenerateGeometry,
    Overlap,
    OverlapBudget,
    Ligature,
    ParityMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextIndexOutcome {
    Candidate(usize),
    Ambiguous,
    Miss,
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct IndexedCharacter {
    pub index: usize,
    pub rect: Rect,
    pub is_break: bool,
}

#[derive(Clone, Debug)]
pub struct PageTextIndex {
    pub page: usize,
    pub page_height: f32,
    pub rotation: i32,
    pub characters: Vec<IndexedCharacter>,
    pub usable: bool,
    pub fallback_reason: Option<TextIndexFallbackReason>,
}

impl PageTextIndex {
    pub fn build(page: usize, model: &TextModel, page_height: f32, rotation: i32) -> Self {
        let mut index = Self {
            page,
            page_height,
            rotation,
            characters: Vec::new(),
            usable: true,
            fallback_reason: None,
        };
        if rotation.rem_euclid(4) != 0 {
            index.usable = false;
            index.fallback_reason = Some(TextIndexFallbackReason::RotatedPage);
            return index;
        }
        if model.characters.is_empty() {
            index.usable = false;
            index.fallback_reason = Some(TextIndexFallbackReason::Empty);
            return index;
        }
        if !model.is_order_isomorphic() {
            index.usable = false;
            index.fallback_reason = Some(TextIndexFallbackReason::NonIsomorphic);
            return index;
        }
        for character in &model.characters {
            let is_break = character.is_hard_line_break || character.is_soft_line_break;
            let rect = Rect::new(
                character.rect.origin.x,
                page_height - character.rect.origin.y - character.rect.size.height,
                character.rect.size.width,
                character.rect.size.height,
            );
            if !is_break {
                if !rect.origin.x.is_finite()
                    || !rect.origin.y.is_finite()
                    || !rect.size.width.is_finite()
                    || !rect.size.height.is_finite()
                    || rect.size.width <= 0.0
                    || rect.size.height <= 0.0
                {
                    index.usable = false;
                    index.fallback_reason = Some(TextIndexFallbackReason::DegenerateGeometry);
                    return index;
                }
                if character.semantic_span_glyph_count > 1
                    || character.semantic_text.chars().count() > 1
                {
                    index.usable = false;
                    index.fallback_reason = Some(TextIndexFallbackReason::Ligature);
                    return index;
                }
            }
            index.characters.push(IndexedCharacter {
                index: character.char_index,
                rect,
                is_break,
            });
        }
        const MAX_OVERLAP_COMPARISONS: usize = 200_000;
        let mut order: Vec<usize> = index
            .characters
            .iter()
            .enumerate()
            .filter(|(_, character)| !character.is_break)
            .map(|(i, _)| i)
            .collect();
        order.sort_unstable_by(|&a, &b| {
            let ax = index.characters[a].rect.origin.x;
            let bx = index.characters[b].rect.origin.x;
            ax.partial_cmp(&bx)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    let ay = index.characters[a].rect.origin.y;
                    let by = index.characters[b].rect.origin.y;
                    ay.partial_cmp(&by).unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        let mut active: Vec<usize> = Vec::new();
        let mut comparisons = 0usize;
        for &current in &order {
            let rect = index.characters[current].rect;
            let current_right = rect.origin.x + rect.size.width;
            active.retain(|&other| {
                let other = index.characters[other].rect;
                other.origin.x + other.size.width - rect.origin.x > 0.01
            });
            for &other in &active {
                comparisons += 1;
                if comparisons > MAX_OVERLAP_COMPARISONS {
                    index.usable = false;
                    index.fallback_reason = Some(TextIndexFallbackReason::OverlapBudget);
                    return index;
                }
                let other = index.characters[other].rect;
                let left = rect.origin.x.max(other.origin.x);
                let right = current_right.min(other.origin.x + other.size.width);
                let top = rect.origin.y.max(other.origin.y);
                let bottom = (rect.origin.y + rect.size.height)
                    .min(other.origin.y + other.size.height);
                if right - left > 0.01 && bottom - top > 0.01 {
                    index.usable = false;
                    index.fallback_reason = Some(TextIndexFallbackReason::Overlap);
                    return index;
                }
            }
            active.push(current);
        }
        index
    }

    pub fn candidate_at(&self, point: PageVec2, tolerance: f32) -> TextIndexOutcome {
        if !self.usable {
            return TextIndexOutcome::Unavailable;
        }
        let tolerance = tolerance.max(0.0);
        let mut exact = None;
        let mut exact_count = 0usize;
        for character in &self.characters {
            if character.is_break {
                continue;
            }
            let rect = character.rect;
            if point.x >= rect.origin.x
                && point.x < rect.origin.x + rect.size.width
                && point.y >= rect.origin.y
                && point.y < rect.origin.y + rect.size.height
            {
                exact = Some(character.index);
                exact_count += 1;
            }
        }
        match exact_count {
            1 => return TextIndexOutcome::Candidate(exact.unwrap_or(0)),
            count if count > 1 => return TextIndexOutcome::Ambiguous,
            _ => {}
        }
        let mut found = None;
        let mut count = 0usize;
        for character in &self.characters {
            if character.is_break {
                continue;
            }
            let rect = character.rect;
            if point.x >= rect.origin.x - tolerance
                && point.x <= rect.origin.x + rect.size.width + tolerance
                && point.y >= rect.origin.y - tolerance
                && point.y <= rect.origin.y + rect.size.height + tolerance
            {
                found = Some(character.index);
                count += 1;
            }
        }
        match count {
            0 => TextIndexOutcome::Miss,
            1 => TextIndexOutcome::Candidate(found.unwrap_or(0)),
            _ => TextIndexOutcome::Ambiguous,
        }
    }

    pub fn hover_candidate(&self, point: PageVec2, tolerance: f32) -> Option<usize> {
        match self.candidate_at(point, tolerance) {
            TextIndexOutcome::Candidate(index) => Some(index),
            _ => None,
        }
    }

    fn disable(&mut self, reason: TextIndexFallbackReason) {
        self.usable = false;
        self.fallback_reason = Some(reason);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParityResult {
    Match,
    ActorOnly,
    CacheOnly,
    Ambiguous,
    Unavailable,
    Mismatch,
}

#[derive(Clone, Debug, Default)]
pub struct PageHitIndex {
    pages: HashMap<usize, PageTextIndex>,
    pub revision: u64,
}

impl PageHitIndex {
    pub fn set_page(
        &mut self,
        page: usize,
        model: &TextModel,
        page_height: f32,
        rotation: i32,
    ) -> bool {
        let index = PageTextIndex::build(page, model, page_height, rotation);
        let usable = index.usable;
        self.pages.insert(page, index);
        usable
    }

    pub fn remove_page(&mut self, page: usize) {
        self.pages.remove(&page);
    }

    pub fn clear(&mut self) {
        self.pages.clear();
    }

    pub fn page(&self, page: usize) -> Option<&PageTextIndex> {
        self.pages.get(&page)
    }

    pub fn candidate_at(
        &self,
        page: usize,
        point: PageVec2,
        tolerance: f32,
    ) -> TextIndexOutcome {
        match self.pages.get(&page) {
            Some(index) => index.candidate_at(point, tolerance),
            None => TextIndexOutcome::Unavailable,
        }
    }

    pub fn hover_candidate(&self, page: usize, point: PageVec2) -> Option<usize> {
        match self.pages.get(&page) {
            Some(index) => index.hover_candidate(point, TEXT_HIT_TOLERANCE),
            None => None,
        }
    }

    pub fn compare_with_actor(
        &mut self,
        page: usize,
        point: PageVec2,
        tolerance: f32,
        actor_index: Option<usize>,
    ) -> ParityResult {
        let Some(index) = self.pages.get_mut(&page) else {
            return ParityResult::Unavailable;
        };
        match index.candidate_at(point, tolerance) {
            TextIndexOutcome::Unavailable => ParityResult::Unavailable,
            TextIndexOutcome::Ambiguous => ParityResult::Ambiguous,
            TextIndexOutcome::Miss => {
                if actor_index.is_some() {
                    ParityResult::ActorOnly
                } else {
                    ParityResult::Match
                }
            }
            TextIndexOutcome::Candidate(candidate) => match actor_index {
                Some(actor) if actor == candidate => ParityResult::Match,
                Some(_) => {
                    index.disable(TextIndexFallbackReason::ParityMismatch);
                    ParityResult::Mismatch
                }
                None => {
                    index.disable(TextIndexFallbackReason::ParityMismatch);
                    ParityResult::CacheOnly
                }
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormWidgetCandidate {
    pub page: usize,
    pub rect: Rect,
    pub name: String,
    pub field_type: i32,
    pub flags: i32,
    pub value: String,
}

impl FormWidgetCandidate {
    pub fn read_only(&self) -> bool {
        self.flags & 1 != 0
    }

    pub fn requires_actor_confirmation(&self) -> bool {
        true
    }

    pub fn contains(&self, point: PageVec2) -> bool {
        point.x >= self.rect.origin.x
            && point.x <= self.rect.origin.x + self.rect.size.width
            && point.y >= self.rect.origin.y
            && point.y <= self.rect.origin.y + self.rect.size.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FormPageState {
    #[default]
    NotLoaded,
    Loaded,
    Unavailable,
}

#[derive(Clone, Debug, Default)]
pub struct FormHitIndex {
    pages: HashMap<usize, Vec<FormWidgetCandidate>>,
    states: HashMap<usize, FormPageState>,
    pub revision: u64,
}

impl FormHitIndex {
    pub fn set_page(&mut self, page: usize, mut widgets: Vec<FormWidgetCandidate>) {
        widgets.sort_by(|a, b| {
            a.rect
                .origin
                .y
                .partial_cmp(&b.rect.origin.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(
                    a.rect
                        .origin
                        .x
                        .partial_cmp(&b.rect.origin.x)
                        .unwrap_or(std::cmp::Ordering::Equal),
                )
        });
        self.pages.insert(page, widgets);
        self.states.insert(page, FormPageState::Loaded);
    }

    pub fn mark_unavailable(&mut self, page: usize) {
        self.pages.remove(&page);
        self.states.insert(page, FormPageState::Unavailable);
    }

    pub fn state(&self, page: usize) -> FormPageState {
        self.states
            .get(&page)
            .copied()
            .unwrap_or(FormPageState::NotLoaded)
    }

    pub fn remove_page(&mut self, page: usize) {
        self.pages.remove(&page);
        self.states.remove(&page);
    }

    pub fn clear(&mut self) {
        self.pages.clear();
        self.states.clear();
    }

    pub fn candidates(&self, page: usize) -> &[FormWidgetCandidate] {
        self.pages.get(&page).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn candidate_at(&self, page: usize, point: PageVec2) -> Option<&FormWidgetCandidate> {
        self.pages
            .get(&page)
            .and_then(|widgets| widgets.iter().rev().find(|widget| widget.contains(point)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{GlyphInfo, PageId, TextRun};

    fn glyph(ch: char, x: f32, y: f32, w: f32, h: f32) -> GlyphInfo {
        GlyphInfo::simple(
            ch as u32,
            ch,
            PageVec2::new(x, y),
            Rect::new(x, y, w, h),
        )
    }

    fn model(glyphs: Vec<GlyphInfo>) -> TextModel {
        TextModel::from_runs(
            PageId(0),
            vec![TextRun {
                font_name: "Helvetica".into(),
                font_size: 12.0,
                matrix_e: 0.0,
                matrix_f: 0.0,
                char_spacing: 0.0,
                word_spacing: 0.0,
                glyphs,
            }],
        )
    }

    #[test]
    fn candidate_matches_character_center_and_converts_pdf_rect_to_top_left() {
        let mut index = PageHitIndex::default();
        let model = model(vec![
            glyph('A', 10.0, 100.0, 6.0, 12.0),
            glyph('B', 16.0, 100.0, 6.0, 12.0),
        ]);
        assert!(index.set_page(0, &model, 200.0, 0));
        let a_center = PageVec2::new(13.0, 200.0 - 106.0);
        assert_eq!(
            index.candidate_at(0, a_center, TEXT_HIT_TOLERANCE),
            TextIndexOutcome::Candidate(0)
        );
        let b_center = PageVec2::new(19.0, 200.0 - 106.0);
        assert_eq!(
            index.candidate_at(0, b_center, TEXT_HIT_TOLERANCE),
            TextIndexOutcome::Candidate(1)
        );
        assert_eq!(
            index.candidate_at(0, PageVec2::new(100.0, 100.0), TEXT_HIT_TOLERANCE),
            TextIndexOutcome::Miss
        );
    }

    #[test]
    fn gap_between_characters_is_ambiguous_within_tolerance() {
        let mut index = PageHitIndex::default();
        let model = model(vec![
            glyph('A', 10.0, 100.0, 6.0, 12.0),
            glyph('B', 17.0, 100.0, 6.0, 12.0),
        ]);
        assert!(index.set_page(0, &model, 200.0, 0));
        let gap = PageVec2::new(16.5, 200.0 - 106.0);
        assert_eq!(
            index.candidate_at(0, gap, TEXT_HIT_TOLERANCE),
            TextIndexOutcome::Ambiguous
        );
    }

    #[test]
    fn overlapping_rotated_ligature_and_degenerate_pages_fall_back_to_actor() {
        let overlap = model(vec![
            glyph('A', 10.0, 100.0, 6.0, 12.0),
            glyph('B', 12.0, 100.0, 6.0, 12.0),
        ]);
        let mut index = PageHitIndex::default();
        assert!(!index.set_page(0, &overlap, 200.0, 0));
        assert_eq!(
            index.page(0).unwrap().fallback_reason,
            Some(TextIndexFallbackReason::Overlap)
        );
        assert_eq!(
            index.candidate_at(0, PageVec2::new(11.0, 95.0), TEXT_HIT_TOLERANCE),
            TextIndexOutcome::Unavailable
        );

        let simple = model(vec![glyph('A', 10.0, 100.0, 6.0, 12.0)]);
        assert!(!index.set_page(1, &simple, 200.0, 1));
        assert_eq!(
            index.page(1).unwrap().fallback_reason,
            Some(TextIndexFallbackReason::RotatedPage)
        );

        let mut ligature_glyph = glyph('A', 10.0, 100.0, 6.0, 12.0);
        ligature_glyph.semantic_text = "fi".into();
        let ligature = model(vec![ligature_glyph]);
        assert!(!index.set_page(2, &ligature, 200.0, 0));
        assert_eq!(
            index.page(2).unwrap().fallback_reason,
            Some(TextIndexFallbackReason::Ligature)
        );

        let degenerate = model(vec![glyph('A', 10.0, 100.0, 0.0, 12.0)]);
        assert!(!index.set_page(3, &degenerate, 200.0, 0));
        assert_eq!(
            index.page(3).unwrap().fallback_reason,
            Some(TextIndexFallbackReason::DegenerateGeometry)
        );
    }

    #[test]
    fn cache_miss_returns_unavailable_when_page_not_loaded() {
        let index = PageHitIndex::default();
        assert_eq!(
            index.candidate_at(4, PageVec2::new(0.0, 0.0), TEXT_HIT_TOLERANCE),
            TextIndexOutcome::Unavailable
        );
    }

    #[test]
    fn parity_records_match_and_disables_on_mismatch() {
        let mut index = PageHitIndex::default();
        let model = model(vec![glyph('A', 10.0, 100.0, 6.0, 12.0)]);
        assert!(index.set_page(0, &model, 200.0, 0));
        let point = PageVec2::new(13.0, 94.0);
        assert_eq!(
            index.compare_with_actor(0, point, TEXT_HIT_TOLERANCE, Some(0)),
            ParityResult::Match
        );
        assert_eq!(
            index.compare_with_actor(0, point, TEXT_HIT_TOLERANCE, Some(5)),
            ParityResult::Mismatch
        );
        assert!(!index.page(0).unwrap().usable);
        assert_eq!(
            index.compare_with_actor(0, point, TEXT_HIT_TOLERANCE, Some(0)),
            ParityResult::Unavailable
        );
    }

    #[test]
    fn dense_text_page_build_stays_fast() {
        let mut glyphs = Vec::new();
        let columns = 80;
        let rows = 50;
        for row in 0..rows {
            for column in 0..columns {
                let x = 10.0 + column as f32 * 7.0;
                let y = 10.0 + row as f32 * 14.0;
                glyphs.push(glyph('A', x, y, 6.0, 12.0));
            }
        }
        let dense = model(glyphs);
        let started = std::time::Instant::now();
        let index = PageTextIndex::build(0, &dense, 1000.0, 0);
        let elapsed = started.elapsed();
        eprintln!(
            "P1PERF dense chars={} usable={} elapsed_us={}",
            dense.characters.len(),
            index.usable,
            elapsed.as_micros()
        );
        assert!(index.usable);
        assert!(
            elapsed.as_millis() < 250,
            "dense page build took {elapsed:?}"
        );
    }

    #[test]
    fn overlap_budget_falls_back_to_actor_for_pathological_columns() {
        let mut glyphs = Vec::new();
        for row in 0..1000 {
            glyphs.push(glyph('A', 10.0, 10.0 + row as f32 * 14.0, 6.0, 12.0));
        }
        let column = model(glyphs);
        let index = PageTextIndex::build(0, &column, 100_000.0, 0);
        assert!(!index.usable);
        assert_eq!(
            index.fallback_reason,
            Some(TextIndexFallbackReason::OverlapBudget)
        );
    }

    #[test]
    fn form_index_distinguishes_not_loaded_loaded_and_unavailable() {
        let mut index = FormHitIndex::default();
        assert_eq!(index.state(0), FormPageState::NotLoaded);
        index.set_page(0, Vec::new());
        assert_eq!(index.state(0), FormPageState::Loaded);
        assert!(index.candidate_at(0, PageVec2::new(1.0, 1.0)).is_none());
        index.mark_unavailable(0);
        assert_eq!(index.state(0), FormPageState::Unavailable);
        assert!(index.candidates(0).is_empty());
        index.clear();
        assert_eq!(index.state(0), FormPageState::NotLoaded);
    }

    #[test]
    fn form_index_returns_candidate_rect_and_requires_actor_confirmation() {
        let mut index = FormHitIndex::default();
        let candidate = FormWidgetCandidate {
            page: 0,
            rect: Rect::new(10.0, 20.0, 80.0, 16.0),
            name: "customer".into(),
            field_type: 1,
            flags: 1,
            value: "Alice".into(),
        };
        assert!(candidate.read_only());
        assert!(candidate.requires_actor_confirmation());
        index.set_page(0, vec![candidate.clone()]);
        assert_eq!(
            index
                .candidate_at(0, PageVec2::new(20.0, 25.0))
                .map(|candidate| candidate.name.as_str()),
            Some("customer")
        );
        assert!(index.candidate_at(0, PageVec2::new(200.0, 25.0)).is_none());
    }
}
