//! Semantic character model for text editing.
//!
//! Ported from ArcPDFKit/Quill's `CharacterInfo` + `ParagraphDataModel` using
//! the architecture documented in `Arc-macOS/docs/text/text-reflow-architecture.md`.
//!
//! The key invariant (§5.9 of the migration spec) is that a text model's
//! `characters` sequence and its `objects` sequence are **order-isomorphic**:
//! each character names the object that owns it by index, and each object
//! records the exact character range it covers. The Swift baseline had a
//! historical undo bug where the two sequences were reordered independently
//! during snapshot restore; encoding the mapping explicitly removes that
//! implicit assumption.

use crate::{PageId, Rect, Vec2};
use std::ops::Range;

/// Where a character's semantic text came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SemanticTextSource {
    /// ToUnicode CMap lookup produced one code point.
    #[default]
    UnicodeMapping,
    /// An ActualText span produced the semantic text (may cover several
    /// code points for a single glyph).
    ActualText,
}

/// One visual glyph in a PDF text object, with its semantic interpretation.
///
/// `char_code` is the anchor (primary key): PDF stores raw charcodes, not
/// Unicode, so write-back uses this value directly. A ligature glyph carries
/// one charcode but several semantic characters; `semantic_span_id` ties the
/// glyphs that belong to one such span and `semantic_span_glyph_count`
/// records how many glyphs produced it.
#[derive(Clone, Debug, PartialEq)]
pub struct CharacterInfo {
    pub char_code: u32,
    /// Full semantic string for this glyph (may be several chars for a
    /// ligature or ActualText span).
    pub semantic_text: String,
    pub semantic_source: SemanticTextSource,
    /// Shared id for glyphs contributing to one multi-character span.
    pub semantic_span_id: Option<u64>,
    /// Position of this glyph within its semantic span.
    pub semantic_span_index: usize,
    /// Number of glyphs in the semantic span (1 for ordinary characters).
    pub semantic_span_glyph_count: usize,
    pub font_name: String,
    pub font_size: f32,
    /// Text object index in the owning `TextModel`.
    pub object_index: usize,
    /// Character index within that object's charcode sequence.
    pub char_index: usize,
    pub origin: Vec2,
    pub advance: f32,
    pub rect: Rect,
    pub char_spacing: f32,
    pub word_spacing: f32,
    /// Kerning applied after this glyph, in 1/1000 em units.
    pub kerning_after: f32,
    pub is_hard_line_break: bool,
    pub is_soft_line_break: bool,
}

impl CharacterInfo {
    /// The single semantic character for simple glyphs, or the first code
    /// point of a multi-character span. Ligatures should use
    /// `semantic_text` instead.
    pub fn semantic_char(&self) -> Option<char> {
        self.semantic_text.chars().next()
    }

    /// Whether this glyph starts a semantic span that must be emitted once
    /// when reconstructing semantic text.
    pub fn starts_semantic_span(&self) -> bool {
        self.semantic_span_index == 0
    }
}

/// One PDF text object in a page's reading order.
#[derive(Clone, Debug, PartialEq)]
pub struct TextObjectInfo {
    pub object_index: usize,
    /// Range into `TextModel.characters` (start..end, half-open).
    pub char_start: usize,
    pub char_end: usize,
    pub font_name: String,
    pub font_size: f32,
    pub matrix_e: f32,
    pub matrix_f: f32,
    pub char_spacing: f32,
    pub word_spacing: f32,
}

/// Immutable snapshot of a page's text, safe to carry across thread and undo
/// boundaries. No PDFium handles are stored.
#[derive(Clone, Debug, PartialEq)]
pub struct TextModel {
    pub page: PageId,
    pub characters: Vec<CharacterInfo>,
    pub objects: Vec<TextObjectInfo>,
}

impl TextModel {
    pub fn new(page: PageId) -> Self {
        Self {
            page,
            characters: Vec::new(),
            objects: Vec::new(),
        }
    }

    /// Build a model from per-object glyph runs in reading order. The runs'
    /// order becomes the canonical object index order; offsets are computed
    /// here so callers cannot desynchronise the two sequences.
    pub fn from_runs(page: PageId, runs: Vec<TextRun>) -> Self {
        let mut model = Self::new(page);
        for (object_index, run) in runs.into_iter().enumerate() {
            let char_start = model.characters.len();
            for (char_index, glyph) in run.glyphs.into_iter().enumerate() {
                model.characters.push(CharacterInfo {
                    char_code: glyph.char_code,
                    semantic_text: glyph.semantic_text,
                    semantic_source: glyph.semantic_source,
                    semantic_span_id: glyph.semantic_span_id,
                    semantic_span_index: glyph.semantic_span_index,
                    semantic_span_glyph_count: glyph.semantic_span_glyph_count,
                    font_name: run.font_name.clone(),
                    font_size: run.font_size,
                    object_index,
                    char_index,
                    origin: glyph.origin,
                    advance: glyph.advance,
                    rect: glyph.rect,
                    char_spacing: run.char_spacing,
                    word_spacing: run.word_spacing,
                    kerning_after: glyph.kerning_after,
                    is_hard_line_break: glyph.is_hard_line_break,
                    is_soft_line_break: glyph.is_soft_line_break,
                });
            }
            model.objects.push(TextObjectInfo {
                object_index,
                char_start,
                char_end: model.characters.len(),
                font_name: run.font_name,
                font_size: run.font_size,
                matrix_e: run.matrix_e,
                matrix_f: run.matrix_f,
                char_spacing: run.char_spacing,
                word_spacing: run.word_spacing,
            });
        }
        model
    }

    /// Reconstruct semantic text, emitting each semantic span once.
    pub fn semantic_string(&self) -> String {
        let mut out = String::new();
        let mut seen_spans: Vec<u64> = Vec::new();
        for character in &self.characters {
            if character.is_hard_line_break {
                out.push('\n');
                continue;
            }
            if character.is_soft_line_break {
                continue;
            }
            if let Some(id) = character.semantic_span_id {
                if seen_spans.contains(&id) {
                    continue;
                }
                seen_spans.push(id);
            }
            out.push_str(&character.semantic_text);
        }
        out
    }

    /// Check the order-isomorphic invariant: every character's object/range
    /// matches the recorded object sequence, and ranges are contiguous.
    pub fn is_order_isomorphic(&self) -> bool {
        let mut cursor = 0usize;
        for (index, object) in self.objects.iter().enumerate() {
            if object.object_index != index
                || object.char_start != cursor
                || object.char_end < object.char_start
                || object.char_end > self.characters.len()
            {
                return false;
            }
            for character in &self.characters[object.char_start..object.char_end] {
                if character.object_index != index {
                    return false;
                }
            }
            cursor = object.char_end;
        }
        cursor == self.characters.len()
    }

    /// Insert `glyphs` at `index`, assigning them to the object that owns that
    /// character position (the last object when inserting at the end). Object
    /// ranges are recomputed so the order-isomorphic invariant keeps holding;
    /// the object's PDF side is resized by `FPDFTextObj_SetCharcodesWithKerning2`.
    pub fn insert_glyphs(&mut self, index: usize, glyphs: Vec<GlyphInfo>) -> bool {
        if glyphs.is_empty() || self.objects.is_empty() || index > self.characters.len() {
            return false;
        }
        let owner = self
            .object_index_at(index)
            .unwrap_or(self.objects.len() - 1);
        let font_name = self.objects[owner].font_name.clone();
        let font_size = self.objects[owner].font_size;
        let char_spacing = self.objects[owner].char_spacing;
        let word_spacing = self.objects[owner].word_spacing;
        let prepared: Vec<CharacterInfo> = glyphs
            .into_iter()
            .map(|glyph| CharacterInfo {
                char_code: glyph.char_code,
                semantic_text: glyph.semantic_text,
                semantic_source: glyph.semantic_source,
                semantic_span_id: glyph.semantic_span_id,
                semantic_span_index: glyph.semantic_span_index,
                semantic_span_glyph_count: glyph.semantic_span_glyph_count,
                font_name: font_name.clone(),
                font_size,
                object_index: owner,
                char_index: 0,
                origin: glyph.origin,
                advance: glyph.advance,
                rect: glyph.rect,
                char_spacing,
                word_spacing,
                kerning_after: glyph.kerning_after,
                is_hard_line_break: glyph.is_hard_line_break,
                is_soft_line_break: glyph.is_soft_line_break,
            })
            .collect();
        let tail = self.characters.split_off(index);
        self.characters.extend(prepared);
        self.characters.extend(tail);
        self.rebuild_ranges();
        true
    }

    /// Delete the characters in `range`. Ranges are recomputed; an object whose
    /// characters are all removed becomes empty (its PDF content is cleared on
    /// write-back) rather than being dropped, because `objects` must stay 1:1
    /// with the page's text objects in order.
    pub fn delete_range(&mut self, range: Range<usize>) -> bool {
        let start = range.start.min(self.characters.len());
        let end = range.end.min(self.characters.len());
        if start >= end {
            return false;
        }
        self.characters.drain(start..end);
        self.rebuild_ranges();
        true
    }

    fn object_index_at(&self, index: usize) -> Option<usize> {
        if self.objects.is_empty() {
            return None;
        }
        if index >= self.characters.len() {
            return self
                .characters
                .last()
                .map(|character| character.object_index)
                .or_else(|| self.objects.last().map(|object| object.object_index));
        }
        self.objects
            .iter()
            .find(|object| index >= object.char_start && index < object.char_end)
            .map(|object| object.object_index)
            .or_else(|| self.objects.last().map(|object| object.object_index))
    }

    /// Re-scan `characters` (grouped by object in order) and refresh each
    /// object's half-open range plus every character's `char_index`.
    fn rebuild_ranges(&mut self) {
        let mut cursor = 0usize;
        for (object_slot, object) in self.objects.iter_mut().enumerate() {
            object.char_start = cursor;
            while cursor < self.characters.len()
                && self.characters[cursor].object_index == object_slot
            {
                self.characters[cursor].char_index = cursor - object.char_start;
                cursor += 1;
            }
            object.char_end = cursor;
        }
    }
}

/// Input to `TextModel::from_runs`: one object's glyph run in reading order.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub font_name: String,
    pub font_size: f32,
    pub matrix_e: f32,
    pub matrix_f: f32,
    pub char_spacing: f32,
    pub word_spacing: f32,
    pub glyphs: Vec<GlyphInfo>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphInfo {
    pub char_code: u32,
    pub semantic_text: String,
    pub semantic_source: SemanticTextSource,
    pub semantic_span_id: Option<u64>,
    pub semantic_span_index: usize,
    pub semantic_span_glyph_count: usize,
    pub origin: Vec2,
    pub advance: f32,
    pub rect: Rect,
    pub kerning_after: f32,
    pub is_hard_line_break: bool,
    pub is_soft_line_break: bool,
}

impl GlyphInfo {
    /// A simple one-codepoint glyph with default span parameters.
    pub fn simple(char_code: u32, semantic: char, origin: Vec2, rect: Rect) -> Self {
        Self {
            char_code,
            semantic_text: semantic.to_string(),
            semantic_source: SemanticTextSource::UnicodeMapping,
            semantic_span_id: None,
            semantic_span_index: 0,
            semantic_span_glyph_count: 1,
            origin,
            advance: rect.size.width,
            rect,
            kerning_after: 0.0,
            is_hard_line_break: false,
            is_soft_line_break: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> TextRun {
        TextRun {
            font_name: "Helvetica".into(),
            font_size: 12.0,
            matrix_e: 10.0,
            matrix_f: 700.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            glyphs: text
                .chars()
                .enumerate()
                .map(|(i, ch)| {
                    GlyphInfo::simple(
                        ch as u32,
                        ch,
                        Vec2::new(i as f32 * 6.0, 0.0),
                        Rect::new(i as f32 * 6.0, 0.0, 6.0, 12.0),
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn model_is_order_isomorphic_across_runs() {
        let model = TextModel::from_runs(PageId(0), vec![run("Hi"), run("there")]);
        assert!(model.is_order_isomorphic());
        assert_eq!(model.semantic_string(), "Hithere");
        assert_eq!(model.objects.len(), 2);
        assert_eq!(model.objects[0].char_start, 0);
        assert_eq!(model.objects[0].char_end, 2);
        assert_eq!(model.objects[1].char_start, 2);
        assert_eq!(model.characters[3].object_index, 1);
        assert_eq!(model.characters[3].char_index, 1);
    }

    #[test]
    fn ligature_span_emits_semantic_text_once() {
        let mut ligature = GlyphInfo::simple(
            0xFB01,
            'ﬁ',
            Vec2::new(0.0, 0.0),
            Rect::new(0.0, 0.0, 8.0, 12.0),
        );
        ligature.semantic_text = "fi".into();
        ligature.semantic_span_id = Some(1);
        let mut run = run("A");
        run.glyphs.push(ligature);
        let model = TextModel::from_runs(PageId(0), vec![run]);
        assert!(model.is_order_isomorphic());
        assert_eq!(model.semantic_string(), "Afi");
        assert_eq!(model.characters[1].char_code, 0xFB01);
    }

    #[test]
    fn structural_breaks_are_preserved_and_soft_breaks_hidden() {
        let mut run = run("ab");
        let mut soft = GlyphInfo::simple(
            b' ' as u32,
            ' ',
            Vec2::new(12.0, 0.0),
            Rect::new(12.0, 0.0, 3.0, 12.0),
        );
        soft.is_soft_line_break = true;
        let mut hard = GlyphInfo::simple(
            b'\n' as u32,
            '\n',
            Vec2::new(15.0, 0.0),
            Rect::new(15.0, 0.0, 0.0, 12.0),
        );
        hard.is_hard_line_break = true;
        run.glyphs.extend([
            soft,
            hard,
            GlyphInfo::simple(
                b'c' as u32,
                'c',
                Vec2::new(15.0, -14.0),
                Rect::new(15.0, -14.0, 6.0, 12.0),
            ),
        ]);
        let model = TextModel::from_runs(PageId(0), vec![run]);
        assert_eq!(model.semantic_string(), "ab\nc");
    }

    #[test]
    fn insert_and_delete_preserve_order_isomorphism() {
        let mut model = TextModel::from_runs(PageId(0), vec![run("Hi")]);
        assert!(model.is_order_isomorphic());

        let glyph = GlyphInfo::simple(0, 'X', Vec2::new(0.0, 0.0), Rect::new(0.0, 0.0, 6.0, 12.0));
        assert!(model.insert_glyphs(1, vec![glyph]));
        assert!(model.is_order_isomorphic());
        assert_eq!(model.semantic_string(), "HXi");
        assert_eq!(model.objects[0].char_end, 3);
        assert_eq!(model.characters[1].object_index, 0);
        assert_eq!(model.characters[1].char_index, 1);

        assert!(model.delete_range(0..1));
        assert!(model.is_order_isomorphic());
        assert_eq!(model.semantic_string(), "Xi");
        assert_eq!(model.objects[0].char_end, 2);
    }

    #[test]
    fn deleting_every_glyph_keeps_empty_object_range() {
        let mut model = TextModel::from_runs(PageId(0), vec![run("ab")]);
        assert!(model.delete_range(0..2));
        assert!(model.is_order_isomorphic());
        assert_eq!(model.objects.len(), 1);
        assert_eq!(model.objects[0].char_start, 0);
        assert_eq!(model.objects[0].char_end, 0);
        assert_eq!(model.semantic_string(), "");
    }
}
