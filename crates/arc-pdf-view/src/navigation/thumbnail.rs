//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use arc_pdf_core::{ContentGeneration, DocumentId, PageId};
use arc_pdf_render::{Priority, RenderFlags, RenderKey, RenderRole, ScaleBucket, TileCoord};
use arc_pdf_runtime::{PdfiumActor, RenderGuard, RenderScope};
use gpui::{
    div, img, px, AppContext, Context, ImageSource, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, StatefulInteractiveElement, Styled, StyledImage,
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
            let image = match result {
                Ok(Ok(raster)) if guard.can_render(generation) => {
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
        let height = (ratio * width + 20.0 + 1.0).max(24.0);
        let page_height = height - 20.0 - 1.0 - 16.0;
        let row = div()
            .id(("thumbnail", index))
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border(px(if selected { 5. } else { 0. }))
            .border_color(colors.accent)
            .bg(if selected { colors.hover } else { colors.surface })
            .on_click(cx.listener(move |_this, _, _, cx| {
                cx.emit(NavigationEvent::SelectPage(index));
            }))
            .child(
                div()
                    .w(px(width - 16.0))
                    .h(px(page_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(colors.surface)
                    .child(if let Some(image) = &thumb.image {
                        img(ImageSource::Render(image.clone()))
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Cover)
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(11.))
                            .text_color(colors.muted)
                            .child(format!("Page {}", index + 1))
                            .into_any_element()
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
