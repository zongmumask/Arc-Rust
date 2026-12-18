//! Rust equivalent of ArcPDFKit's `TextPage` handle wrapper.

use crate::Page;
use crate::{serial, wide};
use crate::{EngineError, Result};
use arc_pdf_model::{Rect, TextSelection};
use arc_pdfium_sys as sys;
use std::ptr::NonNull;

/// PDFium emits one rect per horizontal fragment of a visual line (spaces,
/// kerning and mixed fonts all split a line). ArcPDFKit's
/// `Selection.quadRects()` / `TextHighlightsView.renderSelections()` coalesce
/// consecutive fragments whose vertical ranges overlap within 1pt into a
/// single bounding union, so a line is painted as one connected rect. Mirror
/// that here: both the transient overlay and the committed markup consume
/// these rects as quads.
fn merge_line_rects(rects: Vec<Rect>) -> Vec<Rect> {
    const SAME_LINE_TOLERANCE: f32 = 1.0;

    let mut fragments = rects
        .into_iter()
        .filter(|rect| rect.size.width > 0.0 && rect.size.height > 0.0);
    let Some(mut quad) = fragments.next() else {
        return Vec::new();
    };

    let mut merged = Vec::new();
    for rect in fragments {
        let quad_min_y = quad.origin.y;
        let quad_max_y = quad.origin.y + quad.size.height;
        let rect_min_y = rect.origin.y;
        let rect_max_y = rect.origin.y + rect.size.height;
        let same_line = quad_min_y - SAME_LINE_TOLERANCE <= rect_max_y
            && quad_max_y + SAME_LINE_TOLERANCE >= rect_min_y;
        if same_line {
            let min_x = quad.origin.x.min(rect.origin.x);
            let min_y = quad_min_y.min(rect_min_y);
            let max_x = (quad.origin.x + quad.size.width).max(rect.origin.x + rect.size.width);
            let max_y = quad_max_y.max(rect_max_y);
            quad = Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
        } else {
            merged.push(quad);
            quad = rect;
        }
    }
    merged.push(quad);
    merged
}

/// Owning `FPDF_TEXTPAGE` handle, tied to the borrowed `Page`.
pub struct TextPage<'page> {
    pub(crate) handle: NonNull<sys::fpdf_textpage_t__>,
    _page: &'page Page<'page>,
}

impl<'page> TextPage<'page> {
    pub(crate) fn load(page: &'page Page<'page>) -> Result<Self> {
        let handle =
            serial::with_pdfium(|| unsafe { sys::FPDFText_LoadPage(page.handle.as_ptr()) });
        let handle =
            NonNull::new(handle).ok_or_else(|| EngineError::new("FPDFText_LoadPage failed"))?;
        Ok(Self {
            handle,
            _page: page,
        })
    }

    pub fn char_count(&self) -> usize {
        let count =
            serial::with_pdfium(|| unsafe { sys::FPDFText_CountChars(self.handle.as_ptr()) });
        count.max(0) as usize
    }

    pub fn unicode_at(&self, index: usize) -> Option<char> {
        let raw = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetUnicode(self.handle.as_ptr(), index as i32)
        });
        char::from_u32(raw)
    }

    pub fn text(&self, start: usize, count: usize) -> Result<String> {
        // PDFium writes `count` UCS-2 values plus a trailing terminator; the
        // buffer must hold count + 1 units or the call writes out of bounds.
        let mut units = vec![0u16; count + 1];
        let written = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetText(
                self.handle.as_ptr(),
                start as i32,
                count as i32,
                units.as_mut_ptr(),
            )
        });
        if written == 0 {
            return Ok(String::new());
        }
        // FPDFText_GetText writes UTF-16 code units plus a NUL terminator.
        let len = (written as usize).saturating_sub(1).min(units.len());
        Ok(String::from_utf16_lossy(&units[..len]))
    }

    /// Text whose glyphs lie inside a PDF user-space rectangle. Mirrors
    /// Swift's `FPDFText_GetBoundedText` call used for markup annotations.
    pub fn bounded_text(&self, left: f64, top: f64, right: f64, bottom: f64) -> String {
        let terminator = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetBoundedText(
                self.handle.as_ptr(),
                left.min(right),
                top.max(bottom),
                left.max(right),
                top.min(bottom),
                std::ptr::null_mut(),
                0,
            )
        });
        if terminator <= 1 {
            return String::new();
        }
        let mut units = vec![0u16; terminator as usize + 1];
        let written = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetBoundedText(
                self.handle.as_ptr(),
                left.min(right),
                top.max(bottom),
                left.max(right),
                top.min(bottom),
                units.as_mut_ptr(),
                terminator,
            )
        });
        if written <= 1 {
            return String::new();
        }
        String::from_utf16_lossy(&units[..(written as usize - 1).min(units.len())])
    }

    pub fn char_box(&self, index: usize) -> Option<Rect> {
        let mut left = 0.0f64;
        let mut top = 0.0f64;
        let mut right = 0.0f64;
        let mut bottom = 0.0f64;
        let ok = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetCharBox(
                self.handle.as_ptr(),
                index as i32,
                &mut left,
                &mut right,
                &mut top,
                &mut bottom,
            )
        });
        if ok == 0 {
            return None;
        }
        Some(Rect::new(
            left as f32,
            bottom as f32,
            (right - left) as f32,
            (top - bottom) as f32,
        ))
    }

    /// Character index at a PDF user-space point, with hit tolerance in
    /// points. `-1` means no text nearby; `-3` means an engine error.
    pub fn char_index_at(
        &self,
        x: f64,
        y: f64,
        tolerance_x: f64,
        tolerance_y: f64,
    ) -> Option<usize> {
        let index = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetCharIndexAtPos(self.handle.as_ptr(), x, y, tolerance_x, tolerance_y)
        });
        (index >= 0).then_some(index as usize)
    }

    /// Character range of the word containing `index`, used by double-click.
    pub fn word_range(&self, index: usize) -> (usize, usize) {
        let count = self.char_count();
        if count == 0 {
            return (0, 0);
        }
        let index = index.min(count - 1);
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        if !self.unicode_at(index).is_some_and(is_word) {
            return (index, index + 1);
        }
        let mut start = index;
        while start > 0 && self.unicode_at(start - 1).is_some_and(is_word) {
            start -= 1;
        }
        let mut end = index + 1;
        while end < count && self.unicode_at(end).is_some_and(is_word) {
            end += 1;
        }
        (start, end)
    }

    /// Immutable selection snapshot. PDFium fragments are coalesced into one
    /// box per visual line, then converted from PDF's bottom-left origin to
    /// the reader's top-left page space.
    pub fn selection_snapshot(
        &self,
        start: usize,
        count: usize,
        generation: u64,
    ) -> Result<TextSelection> {
        if count == 0 {
            return Ok(TextSelection::from_indices(
                self._page.id(),
                start,
                start,
                generation,
            ));
        }
        let page_height = self._page.size()?.height;
        let mut rects = Vec::new();
        for index in 0..self.rect_count(start, count) {
            if let Some(rect) = self.rect_at(index) {
                rects.push(Rect::new(
                    rect.origin.x,
                    page_height - rect.origin.y - rect.size.height,
                    rect.size.width,
                    rect.size.height,
                ));
            }
        }
        Ok(TextSelection {
            page: self._page.id(),
            start,
            count,
            text: self.text(start, count)?,
            rects: merge_line_rects(rects),
            generation,
        })
    }

    pub fn rect_count(&self, start: usize, count: usize) -> usize {
        let n = serial::with_pdfium(|| unsafe {
            sys::FPDFText_CountRects(self.handle.as_ptr(), start as i32, count as i32)
        });
        n.max(0) as usize
    }

    pub fn rect_at(&self, index: usize) -> Option<Rect> {
        let mut left = 0.0f64;
        let mut top = 0.0f64;
        let mut right = 0.0f64;
        let mut bottom = 0.0f64;
        let ok = serial::with_pdfium(|| unsafe {
            sys::FPDFText_GetRect(
                self.handle.as_ptr(),
                index as i32,
                &mut left,
                &mut top,
                &mut right,
                &mut bottom,
            )
        });
        if ok == 0 {
            return None;
        }
        Some(Rect::new(
            left as f32,
            bottom as f32,
            (right - left) as f32,
            (top - bottom) as f32,
        ))
    }

    pub fn find(&self, needle: &str) -> Vec<(usize, usize, Rect)> {
        let pattern = wide::to_pdfium(needle);
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFText_FindStart(
                self.handle.as_ptr(),
                pattern.as_ptr(),
                sys::FPDF_MATCHCASE as std::os::raw::c_ulong,
                0,
            )
        });
        if handle.is_null() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        while serial::with_pdfium(|| unsafe { sys::FPDFText_FindNext(handle) }) != 0 {
            let start = serial::with_pdfium(|| unsafe { sys::FPDFText_GetSchResultIndex(handle) })
                .max(0) as usize;
            let count = serial::with_pdfium(|| unsafe { sys::FPDFText_GetSchCount(handle) }).max(0)
                as usize;
            let mut rect = Rect::default();
            for i in 0..self.rect_count(start, count) {
                if let Some(r) = self.rect_at(i) {
                    if i == 0 {
                        rect = r;
                    } else {
                        // Rect::union is not in core yet; extend by min/max below.
                        let min_x = rect.origin.x.min(r.origin.x);
                        let min_y = rect.origin.y.min(r.origin.y);
                        let max_x =
                            (rect.origin.x + rect.size.width).max(r.origin.x + r.size.width);
                        let max_y =
                            (rect.origin.y + rect.size.height).max(r.origin.y + r.size.height);
                        rect = Rect::new(min_x, min_y, max_x - min_x, max_y - min_y);
                    }
                }
            }
            matches.push((start, count, rect));
        }
        serial::with_pdfium(|| unsafe { sys::FPDFText_FindClose(handle) });
        matches
    }
}

impl TextPage<'_> {
    /// Web links (annotations) found on the text page.
    pub fn page_link(&self) -> Result<crate::PageLink> {
        crate::PageLink::load_under(self)
    }
}

impl Drop for TextPage<'_> {
    fn drop(&mut self) {
        serial::with_pdfium(|| unsafe { sys::FPDFText_ClosePage(self.handle.as_ptr()) })
    }
}

#[cfg(test)]
mod tests {
    use super::merge_line_rects;
    use arc_pdf_model::Rect;

    #[test]
    fn merges_fragments_of_one_line_into_a_single_box() {
        let rects = vec![
            Rect::new(10.0, 20.0, 12.0, 10.0),
            Rect::new(27.0, 20.5, 8.0, 10.0),
            Rect::new(40.0, 19.5, 15.0, 11.0),
        ];
        assert_eq!(
            merge_line_rects(rects),
            vec![Rect::new(10.0, 19.5, 45.0, 11.0)]
        );
    }

    #[test]
    fn keeps_distinct_lines_separate() {
        let rects = vec![
            Rect::new(10.0, 20.0, 12.0, 10.0),
            Rect::new(27.0, 20.5, 8.0, 10.0),
            Rect::new(10.0, 40.0, 20.0, 10.0),
            Rect::new(35.0, 41.0, 6.0, 10.0),
        ];
        assert_eq!(
            merge_line_rects(rects),
            vec![
                Rect::new(10.0, 20.0, 25.0, 10.5),
                Rect::new(10.0, 40.0, 31.0, 11.0),
            ]
        );
    }

    #[test]
    fn merges_with_one_point_vertical_tolerance_only() {
        let rects = vec![
            Rect::new(0.0, 20.0, 10.0, 10.0),
            Rect::new(15.0, 31.0, 10.0, 10.0),
            Rect::new(30.0, 43.0, 10.0, 10.0),
        ];
        assert_eq!(
            merge_line_rects(rects),
            vec![
                Rect::new(0.0, 20.0, 25.0, 21.0),
                Rect::new(30.0, 43.0, 10.0, 10.0),
            ]
        );
    }

    #[test]
    fn drops_degenerate_fragments() {
        let rects = vec![Rect::new(0.0, 0.0, 0.0, 0.0), Rect::new(5.0, 8.0, 4.0, 6.0)];
        assert_eq!(merge_line_rects(rects), vec![Rect::new(5.0, 8.0, 4.0, 6.0)]);
    }
}
