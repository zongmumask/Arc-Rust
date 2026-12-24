use crate::{PageId, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupSubtype {
    Highlight,
    Underline,
    Squiggly,
    Strikeout,
}

impl MarkupSubtype {
    pub fn as_raw(self) -> i32 {
        match self {
            Self::Highlight => 9,
            Self::Underline => 10,
            Self::Squiggly => 11,
            Self::Strikeout => 12,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::Squiggly => "Squiggly",
            Self::Strikeout => "Strikeout",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkupStyle {
    pub subtype: MarkupSubtype,
    pub color: (f32, f32, f32),
}

impl Default for MarkupStyle {
    fn default() -> Self {
        Self {
            subtype: MarkupSubtype::Highlight,
            color: (1.0, 0.84, 0.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextSelection {
    pub page: PageId,
    pub start: usize,
    pub count: usize,
    pub text: String,
    pub rects: Vec<Rect>,
    pub generation: u64,
}

impl Default for TextSelection {
    fn default() -> Self {
        Self {
            page: PageId(0),
            start: 0,
            count: 0,
            text: String::new(),
            rects: Vec::new(),
            generation: 0,
        }
    }
}

impl TextSelection {
    pub fn is_empty(&self) -> bool {
        self.count == 0 || self.rects.is_empty()
    }

    pub fn bounds(&self) -> Option<Rect> {
        let first = self.rects.first().copied()?;
        let mut min_x = first.origin.x;
        let mut min_y = first.origin.y;
        let mut max_x = first.origin.x + first.size.width;
        let mut max_y = first.origin.y + first.size.height;
        for rect in self.rects.iter().skip(1) {
            min_x = min_x.min(rect.origin.x);
            min_y = min_y.min(rect.origin.y);
            max_x = max_x.max(rect.origin.x + rect.size.width);
            max_y = max_y.max(rect.origin.y + rect.size.height);
        }
        Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
    }

    pub fn from_indices(page: PageId, a: usize, b: usize, generation: u64) -> Self {
        Self {
            page,
            start: a.min(b),
            count: a.abs_diff(b),
            text: String::new(),
            rects: Vec::new(),
            generation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_from_indices_is_order_independent() {
        let forward = TextSelection::from_indices(PageId(0), 3, 9, 1);
        let backward = TextSelection::from_indices(PageId(0), 9, 3, 1);
        assert_eq!(forward, backward);
        assert_eq!(forward.start, 3);
        assert_eq!(forward.count, 6);
    }

    #[test]
    fn bounds_unions_line_boxes() {
        let selection = TextSelection {
            rects: vec![
                Rect::new(10.0, 20.0, 30.0, 5.0),
                Rect::new(12.0, 30.0, 20.0, 5.0),
            ],
            ..Default::default()
        };
        assert_eq!(selection.bounds(), Some(Rect::new(10.0, 20.0, 30.0, 15.0)));
    }
}
