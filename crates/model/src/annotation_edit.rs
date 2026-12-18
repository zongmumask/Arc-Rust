//! Send-safe description of a drawing annotation.
//!
//! Used as the payload for creation/removal commands so every toolbar tool
//! has one reversible representation, matching Swift's `DrawingStroke` /
//! `DrawingShape` snapshots crossing the pdfium queue boundary.

use crate::{PageId, Rect, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationKind {
    TextNote,
    Ink,
    Highlighter,
    Rectangle,
    Circle,
    Line,
    Arrow,
    Stamp,
    Link,
}

impl AnnotationKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::TextNote => "Sticky Note",
            Self::Ink => "Pen Stroke",
            Self::Highlighter => "Highlighter Stroke",
            Self::Rectangle => "Rectangle",
            Self::Circle => "Circle",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Stamp => "Sticker",
            Self::Link => "Link",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationEdit {
    pub page: PageId,
    pub kind: AnnotationKind,
    /// Bounding box in page view space (top-left origin, PDF points).
    pub rect: Rect,
    /// Ink path points in page view space; empty for non-ink kinds.
    pub points: Vec<Vec2>,
    pub color: (f32, f32, f32),
    pub opacity: f32,
    pub line_width: f32,
    /// Sticky-note contents or sticker glyph.
    pub contents: String,
}

/// Send-safe editable description of an existing annotation.
///
/// Unlike `AnnotationEdit` (which describes a drawable annotation suitable for
/// creation/removal), this snapshot carries every field a typed annotation
/// inspector can edit, including PDF dictionary keys and markup quad points.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationState {
    pub page: PageId,
    pub index: usize,
    pub subtype_raw: i32,
    /// Bounding box in page view space (top-left origin, PDF points).
    pub rect: Rect,
    pub color: (f32, f32, f32),
    pub alpha: f32,
    pub fill_color: Option<(f32, f32, f32)>,
    pub fill_alpha: f32,
    pub border_width: f32,
    pub contents: String,
    pub title: String,
    pub name: String,
    pub date_format: String,
    /// PDF user space quad points: `[x1, y1, x2, y2, x3, y3, x4, y4]`.
    pub quads: Vec<[f32; 8]>,
    pub shape_type: String,
}

impl AnnotationEdit {
    pub fn ink(
        page: PageId,
        points: Vec<Vec2>,
        color: (f32, f32, f32),
        opacity: f32,
        line_width: f32,
        highlighter: bool,
    ) -> Self {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for point in &points {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
        }
        let pad = line_width.max(2.0) / 2.0;
        Self {
            page,
            kind: if highlighter {
                AnnotationKind::Highlighter
            } else {
                AnnotationKind::Ink
            },
            rect: Rect::new(
                min_x - pad,
                min_y - pad,
                (max_x - min_x) + pad * 2.0,
                (max_y - min_y) + pad * 2.0,
            ),
            points,
            color,
            opacity,
            line_width,
            contents: String::new(),
        }
    }

    pub fn shape(
        page: PageId,
        kind: AnnotationKind,
        start: Vec2,
        end: Vec2,
        color: (f32, f32, f32),
        line_width: f32,
    ) -> Self {
        let pad = (line_width / 2.0).max(2.0) + 2.0;
        Self {
            page,
            kind,
            rect: Rect::new(
                start.x.min(end.x) - pad,
                start.y.min(end.y) - pad,
                (start.x - end.x).abs() + pad * 2.0,
                (start.y - end.y).abs() + pad * 2.0,
            ),
            points: vec![start, end],
            color,
            opacity: 1.0,
            line_width,
            contents: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AnnotationState {
        AnnotationState {
            page: PageId(3),
            index: 1,
            subtype_raw: 9,
            rect: Rect::new(10.0, 20.0, 80.0, 12.0),
            color: (1.0, 0.5, 0.0),
            alpha: 0.75,
            fill_color: None,
            fill_alpha: 1.0,
            border_width: 1.5,
            contents: "note".into(),
            title: "Annotator".into(),
            name: "HL".into(),
            date_format: "D:YYYY".into(),
            quads: vec![[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]],
            shape_type: "Rectangle".into(),
        }
    }

    #[test]
    fn annotation_state_partial_eq_compares_all_editable_fields() {
        let baseline = state();
        assert_eq!(baseline, state());

        let mut changed = baseline.clone();
        changed.contents = "edited".into();
        assert_ne!(baseline, changed);

        let mut changed = baseline.clone();
        changed.quads.clear();
        assert_ne!(baseline, changed);
    }
}
