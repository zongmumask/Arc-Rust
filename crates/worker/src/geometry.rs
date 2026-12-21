//! Pure geometry helpers mirroring `DocumentView` in the Swift app.
//!
//! Coordinates are in unscaled PDF points, top-left origin. Zoom is applied
//! only when painting; tile keys and visibility calculations stay stable
//! across zoom changes.

use arc_pdf_model::{Rect, Size};
use arc_pdf_render::Viewport;

/// Vertical gap between pages. Swift `DocumentView.lineSpacing` defaults to
/// 4pt; the Rust reader uses a 6pt gap for clear separation at any zoom.
pub const LINE_SPACING_PT: f32 = 6.0;
/// Horizontal page margin.
pub const PAGE_MARGIN_PT: f32 = 2.0;
/// Bottom toolbar clearance supplied by PDFViewController.
pub const BOTTOM_INSET_PT: f32 = 52.0;
/// Tile cell size in points (Swift PageView.fixedTileSize).
pub const TILE_SIZE_PT: f32 = 128.0;
/// Preview base scale and pixel cap (Swift Constants.previewScale).
pub const PREVIEW_BASE_SCALE: f32 = 2.0;
pub const PREVIEW_MAX_PIXELS: f32 = 1600.0;

/// pdfcraft-style whole-page rendering: the ordinary page picture is one
/// whole-page render at the exact device scale, clamped only by the GPU
/// texture side limit. `BASE_SIDE=2048` in pdfcraft belongs to signature drag
/// and editing backgrounds, not to ordinary reading pages.
pub const PAGE_MAX_SIDE_PX: f32 = 4096.0;
pub const PAGE_MAX_PIXELS: f32 = 64.0e6;

/// Exact device scale for a whole-page raster: `zoom × device`. If the exact
/// raster exceeds the texture side/area budget, the whole-page picture is
/// capped to that budget and detail is supplied by separately requested
/// tiles. Returns `(scale, capped)` where `capped == true` means tiles are
/// eligible for the page.
pub fn whole_page_scale(page_size: Size, zoom: f32, device: f32) -> (f32, bool) {
    let exact = (zoom * device).max(1e-6);
    let w = page_size.width.max(1.0);
    let h = page_size.height.max(1.0);
    let exact_side = exact * w.max(h);
    let exact_pixels = exact * exact * w * h;
    if exact_side <= PAGE_MAX_SIDE_PX && exact_pixels <= PAGE_MAX_PIXELS {
        return (exact, false);
    }
    let by_side = PAGE_MAX_SIDE_PX / w.max(h);
    let by_area = (PAGE_MAX_PIXELS / (w * h)).sqrt();
    let cap = by_side.min(by_area);
    if cap >= 1e-6 {
        (cap, true)
    } else {
        (exact, true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageFrame {
    pub index: usize,
    pub rect: Rect,
    pub size_pt: Size,
}

/// Compute the vertically-stacked, horizontally-centered page frames.
pub fn page_frame(page_sizes: &[Size]) -> Vec<PageFrame> {
    let content_width = page_sizes
        .iter()
        .map(|size| size.width + PAGE_MARGIN_PT * 2.0)
        .fold(0.0f32, f32::max);
    let mut y = 0.0;
    page_sizes
        .iter()
        .enumerate()
        .map(|(index, size)| {
            let frame = Rect::new(
                (content_width - size.width) * 0.5,
                y,
                size.width,
                size.height,
            );
            y += size.height + LINE_SPACING_PT;
            PageFrame {
                index,
                rect: frame,
                size_pt: *size,
            }
        })
        .collect()
}

/// Content height used to clamp the fixed prefetch band at document edges.
pub fn content_height(page_frames: &[PageFrame]) -> f32 {
    page_frames
        .last()
        .map(|frame| frame.rect.origin.y + frame.rect.size.height)
        .unwrap_or(0.0)
        + BOTTOM_INSET_PT
}

/// Pages whose frames intersect the fixed extended prefetch band.
///
/// Matches macOS `DocumentView.didScrollSinglePageScroll`:
/// `visibleRect.insetBy(dx: 0, dy: -preloadVerticalMargin)` with
/// `preloadVerticalMargin = visibleRect.height * 0.8`. Width is unchanged and
/// the band is bounded by the document's top and bottom.
pub fn visible_pages(page_frames: &[PageFrame], viewport: &Viewport) -> Vec<usize> {
    let prefetch = viewport.prefetch_bounded(content_height(page_frames));
    page_frames
        .iter()
        .filter(|frame| prefetch.intersects(frame.rect))
        .map(|frame| frame.index)
        .collect()
}

/// Pages whose frames intersect the strict visible rect.
pub fn strictly_visible_pages(page_frames: &[PageFrame], viewport: &Viewport) -> Vec<usize> {
    page_frames
        .iter()
        .filter(|frame| viewport.visible.intersects(frame.rect))
        .map(|frame| frame.index)
        .collect()
}

/// Preview scale: base 2x, capped so neither dimension exceeds 1600 px.
pub fn preview_scale(page_size: Size) -> f32 {
    let raw_width = page_size.width * PREVIEW_BASE_SCALE;
    let raw_height = page_size.height * PREVIEW_BASE_SCALE;
    let downscale = (PREVIEW_MAX_PIXELS / raw_width.max(raw_height)).min(1.0);
    PREVIEW_BASE_SCALE * downscale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_stacked_and_centered() {
        let frames = page_frame(&[Size::new(100.0, 200.0), Size::new(200.0, 100.0)]);
        assert_eq!(frames[0].rect.origin.x, 52.0);
        assert_eq!(frames[0].rect.origin.y, 0.0);
        assert_eq!(frames[1].rect.origin.x, 2.0);
        assert_eq!(frames[1].rect.origin.y, 206.0);
    }

    #[test]
    fn whole_page_scale_is_exact_until_tile_threshold() {
        // A4-ish page at 100% on a 2x display: exact 2x, no tiling.
        let (scale, capped) = whole_page_scale(Size::new(595.0, 842.0), 1.0, 2.0);
        assert!(!capped);
        assert!((scale - 2.0).abs() < 1e-4);
        // Deep zoom on a large page exceeds the texture side limit -> capped.
        let (scale, capped) = whole_page_scale(Size::new(2000.0, 3000.0), 4.0, 2.0);
        assert!(capped);
        assert!(scale <= PAGE_MAX_SIDE_PX / 3000.0 + 1e-4);
        // A4 at the reported 2.496 zoom is capped to the 4096 texture side.
        let (scale, capped) = whole_page_scale(Size::new(596.0, 843.0), 2.496, 2.0);
        assert!(capped);
        assert!(scale * 843.0 <= PAGE_MAX_SIDE_PX + 1e-3);
    }

    #[test]
    fn prefetch_includes_pages_outside_strict_view() {
        let frames = page_frame(&[Size::new(100.0, 100.0), Size::new(100.0, 100.0)]);
        let viewport = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(visible_pages(&frames, &viewport).len(), 2);
        assert_eq!(strictly_visible_pages(&frames, &viewport).len(), 1);
    }

    #[test]
    fn preview_scale_caps_large_pages() {
        let scale = preview_scale(Size::new(2000.0, 1000.0));
        assert!((scale - 0.8).abs() < 1e-5);
        assert_eq!(preview_scale(Size::new(100.0, 100.0)), 2.0);
    }

    #[test]
    fn prefetch_band_is_fixed_and_bounded_at_document_edges() {
        let frames = page_frame(&[
            Size::new(100.0, 100.0),
            Size::new(100.0, 100.0),
            Size::new(100.0, 100.0),
        ]);
        let top = Viewport::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(top.prefetch().origin.y, -80.0);
        assert_eq!(top.prefetch_bounded(content_height(&frames)).origin.y, 0.0);
        assert_eq!(visible_pages(&frames, &top), vec![0, 1]);

        let bottom = Viewport::new(Rect::new(0.0, 208.0, 100.0, 100.0));
        assert_eq!(visible_pages(&frames, &bottom), vec![1, 2]);

        let wide = Viewport::new(Rect::new(-50.0, 0.0, 200.0, 100.0));
        assert_eq!(wide.prefetch().size.width, 200.0);
    }
}
