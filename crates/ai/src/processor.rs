//! Local document extraction, chunking and Map-Reduce, ported from
//! Arc-AI-Core `Services/AIDocumentProcessor.swift:48-405`.
//! Chunks never split pages; Map runs with 2 attempts per chunk.

use crate::error::{AIError, Result};
use crate::models::ProcessAction;

/// `charsPerToken = 1.3` (AIDocumentProcessor.swift:54).
pub const CHARS_PER_TOKEN: f32 = 1.3;

pub fn estimate_tokens(text: &str) -> usize {
    ((text.chars().count() as f32) / CHARS_PER_TOKEN).ceil() as usize
}

/// `parsePageRange` — supports `all`, `N-M`, `a,b-c` (AIDocumentProcessor.swift:278-...).
pub fn parse_page_range(range: &str, page_count: usize) -> Result<Vec<usize>> {
    let range = range.trim().to_ascii_lowercase();
    if range == "all" || range.is_empty() {
        return Ok((1..=page_count).collect());
    }
    let mut pages = Vec::new();
    for part in range.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            let start: usize = a.trim().parse().map_err(|_| AIError::InvalidResponse)?;
            let end: usize = b.trim().parse().map_err(|_| AIError::InvalidResponse)?;
            if start == 0 || end < start || end > page_count {
                return Err(AIError::InvalidResponse);
            }
            pages.extend(start..=end);
        } else {
            let page: usize = part.parse().map_err(|_| AIError::InvalidResponse)?;
            if page == 0 || page > page_count {
                return Err(AIError::InvalidResponse);
            }
            pages.push(page);
        }
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

/// A chunk of pages: never splits a page (AIDocumentProcessor.swift:103-135).
#[derive(Clone, Debug)]
pub struct PageChunk {
    pub pages: Vec<usize>,
}

pub fn chunk_pages(pages: &[usize], max_tokens: usize) -> Vec<PageChunk> {
    if pages.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = Vec::new();
    let mut current_chars = 0usize;
    let budget = (max_tokens as f32 * CHARS_PER_TOKEN) as usize;
    for &page in pages {
        // Page content length is supplied by the host; here we assume a
        // conservative per-page cost so chunking stays page-aligned.
        let page_cost = 2000usize;
        if !current.is_empty() && current_chars + page_cost > budget {
            chunks.push(PageChunk {
                pages: std::mem::take(&mut current),
            });
            current_chars = 0;
        }
        current.push(page);
        current_chars += page_cost;
    }
    if !current.is_empty() {
        chunks.push(PageChunk { pages: current });
    }
    chunks
}

/// Map-Reduce prompt for one chunk/action (AIDocumentProcessor.swift:324-375).
pub fn map_prompt(action: ProcessAction, text: &str, language: Option<&str>) -> String {
    let instruction = match action {
        ProcessAction::Summarize => "Summarize the following document pages concisely.",
        ProcessAction::Translate => "Translate the following document pages",
        ProcessAction::Outline => {
            "Generate a nested Markdown outline with page numbers for the following pages."
        }
    };
    match action {
        ProcessAction::Translate => format!(
            "{instruction} into {}.\n\n---\n{text}\n---",
            language.unwrap_or("English")
        ),
        _ => format!("{instruction}\n\n---\n{text}\n---"),
    }
}

pub fn reduce_prompt(action: ProcessAction, summaries: &[String]) -> String {
    let instruction = match action {
        ProcessAction::Summarize => "Combine these partial summaries into one coherent summary.",
        ProcessAction::Translate => {
            "Combine these partial translations into one coherent translation."
        }
        ProcessAction::Outline => {
            "Merge these partial outlines into one coherent nested Markdown outline."
        }
    };
    format!("{instruction}\n\n{}", summaries.join("\n\n---\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_range_all() {
        assert_eq!(parse_page_range("all", 3).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn page_range_mixed() {
        assert_eq!(parse_page_range("1,3-5", 6).unwrap(), vec![1, 3, 4, 5]);
    }

    #[test]
    fn chunks_never_split_pages() {
        let chunks = chunk_pages(&[1, 2, 3, 4, 5], 1000);
        let flat: Vec<usize> = chunks
            .iter()
            .flat_map(|c| c.pages.iter().copied())
            .collect();
        assert_eq!(flat, vec![1, 2, 3, 4, 5]);
    }
}
