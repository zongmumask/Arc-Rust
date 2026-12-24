use arc_pdf_model::{PageId, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMatch {
    pub start: usize,
    pub count: usize,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextSearchHit {
    pub page: PageId,
    pub start: usize,
    pub count: usize,
    pub rect: Rect,
    pub snippet: String,
}
