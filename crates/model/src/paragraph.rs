//! Port of Swift `ParagraphDataModel`'s reflow/editing core (PDFium-free).
//!
//! Phase 1 building block for aligning Edit-mode text editing with macOS: owns
//! the character sequence, performs word-wrap reflow, and answers cursor
//! geometry. No PDFium handle, no GPUI widget — unit-testable. The engine feeds
//! glyph metrics in and folds the model back into a `TextModel`; the UI feeds
//! keystrokes.
//!
//! Coordinate space: PDF user space (bottom-left origin), matching Swift. A
//! `Rect`'s `origin.y` is the glyph-box bottom; `em = font_size * |matrix.d|`.
//! The engine/UI layers convert to the reader's top-left space at the boundary.

use crate::{PageId, Rect, SemanticTextSource, Vec2};
use std::ops::Range;

/// 2D affine matrix matching PDF's `FS_MATRIX` (a,b,c,d,e,f).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Matrix {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub const fn translated(e: f32, f: f32) -> Self {
        Self {
            e,
            f,
            ..Self::IDENTITY
        }
    }
}

impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Horizontal alignment (only `Left` is exercised in phase 1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlignment {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// One editable glyph. Mirrors the editable subset of Swift `CharacterInfo`.
#[derive(Clone, Debug, PartialEq)]
pub struct ParagraphChar {
    pub char_code: u32,
    pub semantic_text: String,
    pub semantic_source: SemanticTextSource,
    pub matrix: Matrix,
    pub font_size: f32,
    /// Raw glyph advance in user space (before spacing). `<= 0` means "skip".
    pub advance: f32,
    /// Glyph bounding box in PDF user space (bottom-left origin).
    pub rect: Rect,
    pub char_spacing: f32,
    pub word_spacing: f32,
    pub kerning_after: f32,
    pub is_hard_line_break: bool,
    pub is_soft_line_break: bool,
    pub is_tab: bool,
}

impl ParagraphChar {
    /// Display em-box height used for caret sizing.
    pub fn em(&self) -> f32 {
        self.font_size * self.matrix.d.abs()
    }

    /// Effective user-space width used for layout. Approximates Swift
    /// `CharacterInfo.effectiveWidth` by adding spacing on top of the advance.
    pub fn effective_width(&self) -> f32 {
        let mut width = self.advance + self.char_spacing;
        if self.semantic_text == " " {
            width += self.word_spacing;
        }
        width
    }
}

impl Default for ParagraphChar {
    fn default() -> Self {
        Self {
            char_code: 0,
            semantic_text: String::new(),
            semantic_source: SemanticTextSource::UnicodeMapping,
            matrix: Matrix::IDENTITY,
            font_size: 12.0,
            advance: 0.0,
            rect: Rect::default(),
            char_spacing: 0.0,
            word_spacing: 0.0,
            kerning_after: 0.0,
            is_hard_line_break: false,
            is_soft_line_break: false,
            is_tab: false,
        }
    }
}

/// One visually laid-out line produced by reflow.
#[derive(Clone, Debug, PartialEq)]
pub struct ReflowedLine {
    /// Range into `ParagraphModel::characters`, inclusive of any line break.
    pub char_range: Range<usize>,
    pub baseline_y: f32,
    pub width: f32,
    pub y_offset: f32,
}

/// Editable paragraph working copy.
#[derive(Clone, Debug)]
pub struct ParagraphModel {
    pub page: PageId,
    pub characters: Vec<ParagraphChar>,
    pub cursor: usize,
    /// IME composition range (character-index range over `characters`).
    pub marked: Option<Range<usize>>,
    /// Paragraph bounds in PDF user space (Swift `originalBounds`).
    pub bounds: Rect,
    pub baseline_matrix: Matrix,
    pub baseline_y_offset: f32,
    pub original_line_spacing: f32,
    pub has_measured_line_spacing: bool,
    pub measured_line_spacing_font_size: f32,
    pub line_spacing_multiplier: f32,
    pub paragraph_after_spacing: f32,
    pub is_single_line: bool,
    pub typing_font_size: f32,
    pub alignment: TextAlignment,
    pub reflowed_lines: Vec<ReflowedLine>,
}

impl ParagraphModel {
    pub fn new(page: PageId, bounds: Rect, baseline_matrix: Matrix) -> Self {
        Self {
            page,
            characters: Vec::new(),
            cursor: 0,
            marked: None,
            bounds,
            baseline_matrix,
            baseline_y_offset: 0.0,
            original_line_spacing: 0.0,
            has_measured_line_spacing: false,
            measured_line_spacing_font_size: 0.0,
            line_spacing_multiplier: 1.0,
            paragraph_after_spacing: 0.0,
            is_single_line: false,
            typing_font_size: 12.0,
            alignment: TextAlignment::Left,
            reflowed_lines: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.characters.len()
    }

    pub fn is_empty(&self) -> bool {
        self.characters.is_empty()
    }

    /// Port of Swift `perLineSpacing`. The measured branch ignores prev/next.
    pub fn per_line_spacing(&self) -> f32 {
        if self.has_measured_line_spacing && self.original_line_spacing > 0.001 {
            self.original_line_spacing
        } else {
            self.typing_font_size * 1.2
        }
    }

    fn line_max_font_size(&self, line: &ReflowedLine) -> f32 {
        self.characters[line.char_range.clone()]
            .iter()
            .map(|c| c.font_size * c.matrix.d.abs())
            .fold(0.0, f32::max)
    }

    /// Reflow the paragraph in place and store the resulting lines.
    pub fn reflow(&mut self) {
        let lines = self.build_reflowed_lines();
        self.reflowed_lines = lines;
    }

    /// Port of Swift `buildReflowedLines`. Horizontal text only in phase 1.
    #[allow(unused_assignments)]
    fn build_reflowed_lines(&mut self) -> Vec<ReflowedLine> {
        if self.characters.is_empty()
            || self.bounds.size.width <= 0.0
            || self.bounds.size.height <= 0.0
        {
            return Vec::new();
        }

        let origin_x = self.bounds.origin.x;
        let max_width = if self.is_single_line {
            self.bounds.size.width * 3.0
        } else {
            self.bounds.size.width
        };
        let wrap_boundary = origin_x + max_width;
        let tolerance = 5.0f32;
        let spacing = self.per_line_spacing();
        let multiplier = self.line_spacing_multiplier;
        let para_after = self.paragraph_after_spacing;
        let measured_font = self.measured_line_spacing_font_size;
        let base_baseline = self.baseline_matrix.f + self.baseline_y_offset;

        let mut lines: Vec<ReflowedLine> = Vec::new();
        let mut current_indices: Vec<usize> = Vec::new();
        let mut current_line_max_size = 0.0f32;
        let mut prev_line_max: Option<f32> = None;
        let mut y_offset = 0.0f32;
        let mut pending_para_after = false;
        let mut current_x = origin_x;
        let mut line_start_char_index = 0usize;

        macro_rules! commit_line {
            ($end:expr, $hard:expr) => {{
                let hard_break: bool = $hard;
                if current_indices.is_empty() {
                    let extra = if hard_break || pending_para_after {
                        para_after
                    } else {
                        0.0
                    };
                    pending_para_after = false;
                    let _prev = prev_line_max.unwrap_or(measured_font);
                    y_offset -= spacing * multiplier + extra;
                    prev_line_max = Some(0.0);
                } else {
                    if prev_line_max.is_some() {
                        let extra = if hard_break || pending_para_after {
                            para_after
                        } else {
                            0.0
                        };
                        pending_para_after = false;
                        y_offset -= spacing * multiplier + extra;
                    }
                    let baseline = base_baseline + y_offset;
                    let mut width = 0.0f32;
                    for &index in &current_indices {
                        self.characters[index].matrix.f = baseline;
                        width += self.characters[index].effective_width();
                    }
                    lines.push(ReflowedLine {
                        char_range: line_start_char_index..$end,
                        baseline_y: baseline,
                        width,
                        y_offset,
                    });
                    prev_line_max = Some(current_line_max_size);
                    current_line_max_size = 0.0;
                }
                current_indices.clear();
            }};
        }

        let char_count = self.characters.len();
        for index in 0..char_count {
            let ch = self.characters[index].clone();

            if ch.is_hard_line_break {
                commit_line!(index + 1, false);
                pending_para_after = true;
                current_x = origin_x;
                line_start_char_index = index + 1;
                continue;
            }
            if ch.is_soft_line_break {
                continue;
            }

            if ch.is_tab {
                let actual = ch.font_size * ch.matrix.d.abs();
                let unit = (actual * 2.0).max(8.0);
                let mut stop = origin_x + (((current_x - origin_x) / unit).floor() + 1.0) * unit;
                while stop - current_x < actual.max(1.0) {
                    stop += unit;
                }
                self.characters[index].advance = stop - current_x;
                self.characters[index].matrix.e = current_x;
                current_indices.push(index);
                current_x = stop;
                continue;
            }

            if ch.advance <= 0.0 {
                continue;
            }

            self.characters[index].matrix.e = current_x;
            let effective = self.characters[index].effective_width();
            current_line_max_size = current_line_max_size
                .max(self.characters[index].font_size * self.characters[index].matrix.d.abs());

            let would_exceed = (current_x + effective) > (wrap_boundary + tolerance);
            if would_exceed && !current_indices.is_empty() {
                commit_line!(index, false);
                current_x = origin_x;
                line_start_char_index = index;
                self.characters[index].matrix.e = current_x;
                current_indices.push(index);
                current_x += effective;
            } else {
                current_indices.push(index);
                current_x += effective;
            }
        }

        if !current_indices.is_empty() {
            commit_line!(char_count, false);
        }

        lines
    }

    /// Line containing `pos` (inclusive at the end boundary).
    pub fn line_at(&self, pos: usize) -> Option<&ReflowedLine> {
        self.reflowed_lines
            .iter()
            .find(|line| line.char_range.contains(&pos))
            .or_else(|| {
                self.reflowed_lines
                    .iter()
                    .find(|line| line.char_range.end == pos)
            })
    }

    /// Port of Swift `getCursorIndex(at:)`. Returns a paragraph-local index.
    pub fn cursor_index_at(&self, point: Vec2) -> usize {
        if self.bounds.size.width <= 0.0 || self.bounds.size.height <= 0.0 {
            return 0;
        }
        if !point.x.is_finite() || !point.y.is_finite() {
            return 0;
        }
        let mut closest_index = 0usize;
        let mut closest_distance = f32::INFINITY;
        for (index, ch) in self.characters.iter().enumerate() {
            if ch.is_hard_line_break || ch.is_soft_line_break {
                continue;
            }
            let rect = ch.rect;
            if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
                continue;
            }
            if rect_contains(rect, point) {
                let mid = rect.origin.x + rect.size.width * 0.5;
                return if point.x < mid { index } else { index + 1 };
            }
            let mid_x = rect.origin.x + rect.size.width * 0.5;
            let mid_y = rect.origin.y + rect.size.height * 0.5;
            let dx = point.x - mid_x;
            let dy = point.y - mid_y;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance < closest_distance {
                closest_distance = distance;
                closest_index = index;
            }
        }
        if closest_distance.is_finite() {
            let rect = self.characters[closest_index].rect;
            let mid = rect.origin.x + rect.size.width * 0.5;
            return if point.x < mid {
                closest_index
            } else {
                (closest_index + 1).min(self.characters.len())
            };
        }
        self.characters.len()
    }

    /// Port of Swift `getCursorRect`. Returns the caret rectangle in PDF user
    /// space (bottom-left origin); the caret anchors to the line baseline.
    pub fn cursor_rect(&self) -> Rect {
        if self.bounds.size.width <= 0.0 || self.bounds.size.height <= 0.0 {
            return Rect::default();
        }
        let fallback_baseline = self.baseline_matrix.f + self.baseline_y_offset;
        let descent = 0.2f32;
        let caret = |x: f32, baseline: f32, ch: &ParagraphChar| {
            let em = ch.em();
            Rect::new(x, baseline - em * descent, 1.0, em)
        };

        if self.cursor >= self.characters.len() {
            let last_visible = self.characters.iter().rev().find(|c| {
                !c.is_hard_line_break
                    && !c.is_soft_line_break
                    && c.rect.size.width > 0.0
                    && c.rect.size.height > 0.0
            });
            if let Some(last) = last_visible {
                let baseline = self
                    .line_at(self.cursor)
                    .or_else(|| self.reflowed_lines.last())
                    .map(|line| {
                        let _ = &self.line_max_font_size(line);
                        line.baseline_y
                    })
                    .unwrap_or(fallback_baseline);
                let x = last.rect.origin.x + last.rect.size.width;
                return caret(x, baseline, last);
            }
            return Rect::new(
                self.bounds.origin.x,
                self.bounds.origin.y,
                1.0,
                self.typing_font_size,
            );
        }

        let ch = &self.characters[self.cursor];
        if ch.rect.size.width > 0.0 && ch.rect.size.height > 0.0 {
            let baseline = self
                .line_at(self.cursor)
                .map(|line| line.baseline_y)
                .unwrap_or(fallback_baseline);
            return caret(ch.rect.origin.x, baseline, ch);
        }
        if ch.is_tab {
            let baseline = self
                .line_at(self.cursor)
                .map(|line| line.baseline_y)
                .unwrap_or(fallback_baseline);
            return caret(ch.matrix.e, baseline, ch);
        }
        if ch.is_hard_line_break || ch.is_soft_line_break {
            let is_line_end = self
                .line_at(self.cursor)
                .map(|line| line.char_range.end == self.cursor + 1)
                .unwrap_or(false);
            if is_line_end && self.cursor > 0 {
                let prev = &self.characters[self.cursor - 1];
                if prev.rect.size.width > 0.0 {
                    let baseline = self
                        .line_at(self.cursor)
                        .map(|line| line.baseline_y)
                        .unwrap_or(fallback_baseline);
                    return caret(prev.rect.origin.x + prev.rect.size.width, baseline, prev);
                }
            }
            if self.cursor + 1 < self.characters.len() {
                let next = &self.characters[self.cursor + 1];
                if next.rect.size.width > 0.0 {
                    let baseline = self
                        .line_at(self.cursor + 1)
                        .map(|line| line.baseline_y)
                        .unwrap_or(fallback_baseline);
                    return caret(next.rect.origin.x, baseline, next);
                }
            }
            if self.cursor > 0 {
                let prev = &self.characters[self.cursor - 1];
                if prev.rect.size.width > 0.0 {
                    let baseline = self
                        .line_at(self.cursor - 1)
                        .map(|line| line.baseline_y)
                        .unwrap_or(fallback_baseline);
                    return caret(prev.rect.origin.x + prev.rect.size.width, baseline, prev);
                }
            }
        }

        let baseline = self
            .line_at(self.cursor)
            .map(|line| line.baseline_y)
            .unwrap_or(fallback_baseline);
        caret(ch.matrix.e, baseline, ch)
    }

    /// Insert `text` at `position` (character index), then reflow. Mirrors Swift
    /// `applyInsertText` in the ways that matter for phase 1: new glyphs inherit
    /// the previous glyph's font size/matrix/spacing and cursor advances past
    /// the inserted run.
    pub fn insert_text(&mut self, text: &str, position: usize) {
        if text.is_empty() {
            return;
        }
        let mut pos = position.min(self.characters.len());
        for ch in text.chars() {
            let base = if pos > 0 {
                Some(self.characters[pos - 1].clone())
            } else {
                None
            };
            let (matrix, font_size, advance, char_spacing, word_spacing) = match &base {
                Some(b) => (
                    b.matrix,
                    b.font_size,
                    b.advance,
                    b.char_spacing,
                    b.word_spacing,
                ),
                None => (
                    self.baseline_matrix,
                    self.typing_font_size,
                    self.typing_font_size * 0.5,
                    0.0,
                    0.0,
                ),
            };
            let is_hard = ch == '\n';
            let is_tab = ch == '\t';
            let new = ParagraphChar {
                char_code: ch as u32,
                semantic_text: ch.to_string(),
                semantic_source: SemanticTextSource::UnicodeMapping,
                matrix,
                font_size,
                advance: if is_hard || is_tab { 0.0 } else { advance },
                rect: Rect::default(),
                char_spacing,
                word_spacing,
                kerning_after: 0.0,
                is_hard_line_break: is_hard,
                is_soft_line_break: false,
                is_tab,
            };
            self.characters.insert(pos, new);
            pos += 1;
        }
        self.cursor = pos;
        self.marked = None;
        self.reflow();
    }

    /// Delete the characters in `range`, then reflow. Mirrors Swift `deleteText`.
    pub fn delete_text(&mut self, range: Range<usize>) {
        let start = range.start.min(self.characters.len());
        let end = range.end.min(self.characters.len());
        if start >= end {
            return;
        }
        self.characters.drain(start..end);
        self.cursor = start.min(self.characters.len());
        self.marked = None;
        self.reflow();
    }
}

fn rect_contains(rect: Rect, point: Vec2) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(text: &str, x: f32, advance: f32, font_size: f32) -> ParagraphChar {
        ParagraphChar {
            char_code: text.chars().next().map(|c| c as u32).unwrap_or(0),
            semantic_text: text.to_string(),
            matrix: Matrix::IDENTITY,
            font_size,
            advance,
            rect: Rect::new(x, 0.0, advance, font_size),
            ..Default::default()
        }
    }

    fn model(bounds: Rect) -> ParagraphModel {
        ParagraphModel::new(PageId(0), bounds, Matrix::IDENTITY)
    }

    #[test]
    fn reflow_wraps_when_exceeding_width() {
        let mut m = model(Rect::new(0.0, 0.0, 30.0, 12.0));
        m.characters = vec![
            glyph("a", 0.0, 10.0, 12.0),
            glyph("b", 10.0, 10.0, 12.0),
            glyph("c", 20.0, 10.0, 12.0),
            glyph("d", 30.0, 10.0, 12.0),
        ];
        m.reflow();
        assert_eq!(m.reflowed_lines.len(), 2);
        assert_eq!(m.reflowed_lines[0].char_range, 0..3);
        assert_eq!(m.reflowed_lines[1].char_range, 3..4);
    }

    #[test]
    fn hard_break_starts_new_line() {
        let mut m = model(Rect::new(0.0, 0.0, 100.0, 12.0));
        let mut brk = ParagraphChar {
            is_hard_line_break: true,
            semantic_text: "\n".into(),
            ..Default::default()
        };
        brk.advance = 0.0;
        m.characters = vec![
            glyph("a", 0.0, 10.0, 12.0),
            brk,
            glyph("b", 0.0, 10.0, 12.0),
        ];
        m.reflow();
        assert_eq!(m.reflowed_lines.len(), 2);
    }

    #[test]
    fn insert_text_extends_and_reflows() {
        let mut m = model(Rect::new(0.0, 0.0, 100.0, 12.0));
        m.characters = vec![glyph("a", 0.0, 10.0, 12.0), glyph("b", 10.0, 10.0, 12.0)];
        m.reflow();
        m.insert_text("c", 2);
        assert_eq!(m.len(), 3);
        assert_eq!(m.cursor, 3);
        assert_eq!(m.characters[2].semantic_text, "c");
        assert!(!m.reflowed_lines.is_empty());
    }

    #[test]
    fn delete_text_removes_and_reflows() {
        let mut m = model(Rect::new(0.0, 0.0, 100.0, 12.0));
        m.characters = vec![
            glyph("a", 0.0, 10.0, 12.0),
            glyph("b", 10.0, 10.0, 12.0),
            glyph("c", 20.0, 10.0, 12.0),
        ];
        m.reflow();
        m.cursor = 2;
        m.delete_text(1..2);
        assert_eq!(m.len(), 2);
        assert_eq!(m.characters[1].semantic_text, "c");
        assert_eq!(m.cursor, 1);
    }

    #[test]
    fn cursor_index_snaps_to_half_of_glyph() {
        let mut m = model(Rect::new(0.0, 0.0, 100.0, 12.0));
        m.characters = vec![glyph("a", 0.0, 10.0, 12.0), glyph("b", 10.0, 10.0, 12.0)];
        m.reflow();
        assert_eq!(m.cursor_index_at(Vec2::new(2.0, 6.0)), 0);
        assert_eq!(m.cursor_index_at(Vec2::new(8.0, 6.0)), 1);
    }

    #[test]
    fn cursor_rect_at_end_sits_after_last_glyph() {
        let mut m = model(Rect::new(0.0, 0.0, 100.0, 12.0));
        m.characters = vec![glyph("a", 0.0, 10.0, 12.0), glyph("b", 10.0, 10.0, 12.0)];
        m.reflow();
        m.cursor = 2;
        let rect = m.cursor_rect();
        assert!((rect.origin.x - 20.0).abs() < 0.01);
        assert!((rect.size.height - 12.0).abs() < 0.01);
    }
}
