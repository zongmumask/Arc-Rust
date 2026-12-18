use arc_pdf_model::{PageId, Rect};

/// One match from `TextPage::find`, using PDF page coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMatch {
    pub start: usize,
    pub count: usize,
    pub rect: Rect,
}

/// One text-search hit with its page and snippet.
#[derive(Clone, Debug, PartialEq)]
pub struct TextSearchHit {
    pub page: PageId,
    pub start: usize,
    pub count: usize,
    pub rect: Rect,
    pub snippet: String,
}
