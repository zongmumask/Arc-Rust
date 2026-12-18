use arc_pdf_model::PageId;
use arc_pdfium::{Document, Result};

use crate::TextSearchHit;

/// Search one page for `needle`, returning sendable hits with snippets.
pub fn search_page(document: &Document, page: PageId, needle: &str) -> Result<Vec<TextSearchHit>> {
    let page_handle = document.page(page)?;
    let text = page_handle.text_page()?;
    Ok(text
        .find(needle)
        .into_iter()
        .map(|(start, count, rect)| {
            let snippet = text
                .text(start, count.min(count + 64))
                .unwrap_or_default();
            TextSearchHit {
                page,
                start,
                count,
                rect,
                snippet,
            }
        })
        .collect())
}
