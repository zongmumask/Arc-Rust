//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use arc_pdf_model::{ContentGeneration, DocumentId, PageId};
use arc_pdf_render::{Priority, RenderFlags, RenderKey, RenderRole, ScaleBucket, TileCoord};
use arc_pdf_worker::{PdfiumActor, RenderGuard, RenderScope};
use gpui::{
    div, img, px, AnyElement, AppContext, Context, ImageSource, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, StatefulInteractiveElement, Styled, StyledImage,
};
use std::sync::Arc;

pub(crate) struct Thumbnail {
    pub(crate) actor: PdfiumActor,
    pub(crate) image: Option<Arc<gpui::RenderImage>>,
    pub(crate) guard: Option<RenderGuard>,
    pub(crate) in_flight: bool,
}

impl super::NavigationPanelState {
    pub(crate) fn ensure_visible_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.thumbnails.len() {
            return;
        }
        for i in index.saturating_sub(1)..=(index + 1).min(self.thumbnails.len() - 1) {
            self.request_thumbnail(i, cx);
        }
    }

    /// Row height must match `render_thumbnail_row` exactly so edge checks
    /// land on real row boundaries.
    fn thumbnail_row_height(&self, index: usize, width: f32, cx: &Context<Self>) -> f32 {
        let ratio = self
            .pdf_view
            .as_ref()
            .and_then(|view| view.read(cx).page_size(index))
            .map(|size| {
                if size.width > 0.0 {
                    size.height / size.width
                } else if size.height > 0.0 {
                    1.0
                } else {
                    1.4
                }
            })
            .unwrap_or(1.4);
        (ratio * width + 20.0 + 1.0).max(24.0)
    }

    /// Return the next document-space scroll top for the selected row, or
    /// `None` when the row is already inside the viewport and the list must
    /// stay put.
    ///
    /// This is Swift's `scrollToItems(at: .nearestVerticalEdge)`: the selection
    /// moves freely inside the viewport and only pushes the list once it
    /// crosses the edge in the scroll direction. On reversal the selection
    /// re-enters the viewport and travels toward the opposite edge before the
    /// list follows. The row box includes the page-number label, so pinning by
    /// the row keeps the number visible at the pinned edge.
    fn scroll_top_for_selection(
        row_top: f32,
        row_height: f32,
        scroll_top: f32,
        viewport_height: f32,
    ) -> Option<f32> {
        // The list container has 10pt bottom padding. Treating the viewport
        // bottom as the pin target would put the 20pt page-number label exactly
        // on that edge, where it gets clipped and the number is invisible.
        // Reserve the padding so the whole row, number included, stays visible.
        let bottom_inset = 10.0f32;
        if row_top < scroll_top {
            Some(row_top)
        } else if row_top + row_height > scroll_top + viewport_height - bottom_inset {
            Some(row_top + row_height - viewport_height + bottom_inset)
        } else {
            None
        }
    }

    /// Keep the selected thumbnail visible as the main view scrolls. Called
    /// once per real page change, never on ordinary scroll-triggered renders,
    /// otherwise the selection would pin the viewport and the list could not
    /// reach either end (same mechanism as the annotation list).
    pub(crate) fn ensure_selected_thumbnail_visible(
        &self,
        width: f32,
        viewport_height: f32,
        cx: &Context<Self>,
    ) {
        let index = self.current_page;
        if index >= self.page_count {
            return;
        }
        const PAD: f32 = 10.0;
        const GAP: f32 = 10.0;
        let mut y = PAD;
        for i in 0..index {
            y += self.thumbnail_row_height(i, width, cx) + GAP;
        }
        let row_height = self.thumbnail_row_height(index, width, cx);
        // GPUI reports a negative Y offset when scrolled down; convert it to
        // the positive document-space scroll top used by the row layout.
        let current = -self.scroll_handle.offset().y.as_f32();
        if let Some(next) =
            Self::scroll_top_for_selection(y, row_height, current, viewport_height)
        {
            if (next - current).abs() > 0.5 {
                self.scroll_handle
                    .set_offset(gpui::point(px(0.), px(-next.max(0.))));
            }
        }
    }

    /// Request thumbnails whose rows intersect the sidebar list viewport,
    /// with one row of padding on each side. The sidebar's own scrolling does
    /// not change the main PDF view's VisiblePageChanged, so this must be
    /// driven by the thumbnail scroll handle.
    pub(crate) fn request_thumbnails_in_view(
        &mut self,
        width: f32,
        viewport_height: f32,
        cx: &mut Context<Self>,
    ) {
        if self.page_count == 0 {
            return;
        }
        // GPUI reports a negative Y offset when scrolled down; convert it to
        // the positive document-space viewport top used by the row layout.
        let top = -self.scroll_handle.offset().y.as_f32();
        let bottom = top + viewport_height;
        let pad = 10.0f32;
        let gap = 10.0f32;
        let mut y = pad;
        for index in 0..self.page_count {
            let row_height = self.thumbnail_row_height(index, width, cx);
            if y + row_height + gap >= top - row_height && y <= bottom + row_height {
                self.request_thumbnail(index, cx);
            }
            y += row_height + gap;
            if y > bottom + row_height * 2.0 {
                break;
            }
        }
    }

    pub fn request_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        let thumb = &mut self.thumbnails[index];
        if thumb.in_flight || thumb.image.is_some() {
            return;
        }
        // The worker validates generation with `RenderGuard::can_render`; a
        // guard built from `for_preview` starts at generation 0. Without the
        // reader's live identity, every thumbnail request after an edit is
        // dropped and the Pages grid never leaves its placeholder state.
        let (document, generation) = self
            .pdf_view
            .as_ref()
            .map(|view| {
                let view = view.read(cx);
                (view.document_id(), view.content_generation())
            })
            .unwrap_or((DocumentId(0), ContentGeneration::default()));
        let key = RenderKey {
            document,
            page: PageId(index as u32),
            role: RenderRole::Thumbnail,
            tile: Some(TileCoord {
                col: index as i32,
                row: 0,
            }),
            bucket: ScaleBucket::from_scale(2.0),
            generation,
            flags: RenderFlags::default(),
        };
        let guard =
            RenderGuard::for_preview(key, Priority::Thumbnail, RenderScope::Thumbnail, true);
        guard.set_generation(generation);
        thumb.in_flight = true;
        thumb.guard = Some(guard.clone());
        let actor = thumb.actor.clone();
        let page = PageId(index as u32);
        cx.spawn(async move |this, cx| {
            let result = actor.render_page(page, 2.0, guard.clone()).await;
            let can_render = guard.can_render(generation);
            let image = match result {
                Ok(Ok(raster)) if can_render => Some(arc_pdf_canvas::image_from_raster(&raster)),
                _ => None,
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |panel: &mut Self, cx| {
                    let current_generation = panel
                        .pdf_view
                        .as_ref()
                        .map(|view| view.read(cx).content_generation());
                    if let Some(thumb) = panel.thumbnails.get_mut(page.0 as usize) {
                        thumb.in_flight = false;
                        if current_generation == Some(generation) {
                            if let Some(image) = image {
                                thumb.image = Some(image);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn render_thumbnail_row(
        &self,
        index: usize,
        width: f32,
        cx: &Context<Self>,
        colors: &NavColors,
    ) -> impl IntoElement {
        let selected = index == self.current_page;
        let thumb = &self.thumbnails[index];
        // Mirrors macOS ThumbnailViewController.sizeForItemAt:
        // item = pageRatio * width + indexLabelHeight(20) + labelMargin(1).
        let height = self.thumbnail_row_height(index, width, cx);
        // BackgroundView occupies everything above the label, with a 1pt gap.
        let background_height = (height - 20.0 - 1.0).max(0.0);
        // ThumbnailPageView is inset 8pt on all four sides of BackgroundView.
        let page_height = (background_height - 16.0).max(0.0);
        let hover_color = gpui::hsla(colors.accent.h, colors.accent.s, colors.accent.l, 0.3);
        let accent = colors.accent;
        let make_image = || -> AnyElement {
            if let Some(image) = &thumb.image {
                img(ImageSource::Render(image.clone()))
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Cover)
                    .rounded(px(6.))
                    .into_any_element()
            } else {
                div().into_any_element()
            }
        };
        let row = div()
            .id(("thumbnail", index))
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .items_center()
            .on_click(cx.listener(move |_this, _, _, cx| {
                cx.emit(NavigationEvent::SelectPage(index));
            }))
            .child(
                // BackgroundView: only this layer paints hover/selected rings.
                div()
                    .w(px(width))
                    .h(px(background_height))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .child(if selected {
                        // Accent ring is a padded wrapper behind the image.
                        // The image stays 8pt inset from BackgroundView, and
                        // the 5pt padding becomes the visible selection ring.
                        div()
                            .absolute()
                            .left(px(3.))
                            .top(px(3.))
                            .w(px(width - 6.))
                            .h(px(page_height + 10.))
                            .p(px(5.))
                            .rounded(px(11.))
                            .bg(accent)
                            .child(
                                div()
                                    .w(px(width - 16.))
                                    .h(px(page_height))
                                    .rounded(px(6.))
                                    .overflow_hidden()
                                    .bg(colors.surface)
                                    .child(make_image()),
                            )
                    } else {
                        // Same geometry as the selected ring: 5pt visible
                        // padding around the image, tinted only on hover.
                        div()
                            .absolute()
                            .left(px(3.))
                            .top(px(3.))
                            .w(px(width - 6.))
                            .h(px(page_height + 10.))
                            .p(px(5.))
                            .rounded(px(11.))
                            .hover(move |d| d.bg(hover_color))
                            .child(
                                div()
                                    .w(px(width - 16.))
                                    .h(px(page_height))
                                    .rounded(px(6.))
                                    .overflow_hidden()
                                    .bg(colors.surface)
                                    .child(make_image()),
                            )
                    }),
            )
            .child(
                div()
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(colors.text)
                    .child(format!("{}", index + 1)),
            );
        row
    }
}

#[cfg(test)]
mod tests {
    use crate::NavigationPanelState;

    // Rows are 100pt tall with a 10pt gap and a 10pt top padding; the list
    // viewport is 300pt, so row tops are 10, 120, 230, 340, 450, ...
    const ROW_HEIGHT: f32 = 100.0;
    const VIEWPORT: f32 = 300.0;

    fn row_top(index: u32) -> f32 {
        10.0 + index as f32 * (ROW_HEIGHT + 10.0)
    }

    fn next_top(index: u32, scroll_top: f32) -> Option<f32> {
        NavigationPanelState::scroll_top_for_selection(
            row_top(index),
            ROW_HEIGHT,
            scroll_top,
            VIEWPORT,
        )
    }

    #[test]
    fn selection_moves_inside_viewport_without_scrolling() {
        // Initial state: row 0 sits at the top of the list.
        assert_eq!(next_top(0, 0.0), None);
        // Scrolling down one page: row 1 is still fully visible.
        assert_eq!(next_top(1, 0.0), None);
    }

    #[test]
    fn pinning_bottom_keeps_page_number_visible() {
        // Row 2's bottom (330) passes the viewport bottom (300). Reserve the
        // 10pt bottom padding so the row bottom lands at 320, leaving the
        // page-number label fully inside the visible area.
        let next = next_top(2, 0.0).expect("should pin to bottom");
        assert_eq!(next + VIEWPORT, row_top(2) + ROW_HEIGHT + 10.0);
        assert!(next + VIEWPORT > row_top(2) + ROW_HEIGHT);
        // Going further down keeps pushing the list with the row pinned.
        let next = next_top(3, next).expect("should keep pinning");
        assert_eq!(next + VIEWPORT, row_top(3) + ROW_HEIGHT + 10.0);
    }

    #[test]
    fn reversal_moves_selection_inside_viewport_before_list_follows() {
        // Row 3 was pinned at the bottom. Going back to row 2 keeps the list
        // still: the selection re-enters the viewport first.
        assert_eq!(next_top(2, 130.0), None);
        // Row 1 now crosses the upper edge -> pin its top to the viewport top.
        let next = next_top(1, 130.0).expect("should pin to top");
        assert_eq!(next, row_top(1));
        // Continuing upward keeps pushing the list.
        let next = next_top(0, next).expect("should keep pinning");
        assert_eq!(next, row_top(0));
    }
}
