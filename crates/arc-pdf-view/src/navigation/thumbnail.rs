//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use arc_pdf_core::{ContentGeneration, DocumentId, PageId};
use arc_pdf_render::{Priority, RenderFlags, RenderKey, RenderRole, ScaleBucket, TileCoord};
use arc_pdf_runtime::{PdfiumActor, RenderGuard, RenderScope};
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
            let ratio = self
                .pdf_view
                .as_ref()
                .and_then(|view| {
                    view.read(cx)
                        .page_size(index)
                        .map(|size| (size.height, size.width))
                })
                .map(|(h, w)| {
                    if w > 0.0 {
                        h / w
                    } else if h > 0.0 {
                        1.0
                    } else {
                        1.4
                    }
                })
                .unwrap_or(1.4);
            let row_height = (ratio * width + 20.0 + 1.0).max(24.0);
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
            tile: Some(TileCoord { col: index as i32, row: 0 }),
            bucket: ScaleBucket::from_scale(2.0),
            generation,
            flags: RenderFlags::default(),
        };
        let guard = RenderGuard::for_preview(
            key,
            Priority::Thumbnail,
            RenderScope::Thumbnail,
            true,
        );
        guard.set_generation(generation);
        thumb.in_flight = true;
        thumb.guard = Some(guard.clone());
        let actor = thumb.actor.clone();
        let page = PageId(index as u32);
        cx.spawn(async move |this, cx| {
            let result = actor.render_page(page, 2.0, guard.clone()).await;
            let can_render = guard.can_render(generation);
            let image = match result {
                Ok(Ok(raster)) if can_render => {
                    Some(crate::page_view::image_from_raster(&raster))
                }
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
        // Mirrors macOS ThumbnailViewController.sizeForItemAt:
        // item = pageRatio * width + indexLabelHeight(20) + labelMargin(1).
        let height = (ratio * width + 20.0 + 1.0).max(24.0);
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
