//! Navigation tab implementation; mirrors one Swift child controller.

use super::NavigationEvent;
use arc_pdf_core::PageId;
use arc_pdf_engine::Raster;
use arc_pdf_viewer::{PdfiumActor, RenderGuard};
use gpui::{
    div, img, px, AppContext, Context, ImageSource, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};
use std::sync::Arc;

pub(crate) struct Thumbnail {
    pub(crate) actor: PdfiumActor,
    pub(crate) image: Option<Arc<gpui::RenderImage>>,
    pub(crate) guard: Option<RenderGuard>,
    pub(crate) in_flight: bool,
}


impl super::NavigationPanelController {
    pub(crate) fn ensure_visible_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.thumbnails.len() {
            return;
        }
        for i in index.saturating_sub(1)..=(index + 1).min(self.thumbnails.len() - 1) {
            self.request_thumbnail(i, cx);
        }
    }

    pub(crate) fn request_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        let thumb = &mut self.thumbnails[index];
        if thumb.in_flight || thumb.image.is_some() {
            return;
        }
        let guard = RenderGuard::new(true);
        thumb.in_flight = true;
        thumb.guard = Some(guard.clone());
        let actor = thumb.actor.clone();
        let page = PageId(index as u32);
        cx.spawn(async move |this, cx| {
            let result = actor.render_page(page, 2.0, guard.clone()).await;
            let image = match result {
                Ok(Ok(raster)) if guard.valid() => Some(image_from_raster(&raster)),
                _ => None,
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |panel: &mut Self, _| {
                    if let Some(thumb) = panel.thumbnails.get_mut(page.0 as usize) {
                        thumb.in_flight = false;
                        if let Some(image) = image {
                            thumb.image = Some(image);
                        }
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn render_thumbnail_row(&self, index: usize, width: f32, cx: &Context<Self>) -> impl IntoElement {
        let selected = index == self.current_page;
        let thumb = &self.thumbnails[index];
        let ratio = 792.0 / 612.0;
        let height = width * ratio + 20.0;
        let mut row = div()
            .id(("thumbnail", index))
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .bg(if selected { gpui::rgb(0x2A_4A78) } else { gpui::rgb(0x1E_1E1E) })
            .on_click(cx.listener(move |_this, _, _, cx| {
                cx.emit(NavigationEvent::SelectPage(index));
            }));
        row = row.child(
            div()
                .w(px(width - 16.0))
                .h(px(height - 22.0))
                .flex()
                .items_center()
                .justify_center()
                .child(if let Some(image) = &thumb.image {
                    img(ImageSource::Render(image.clone()))
                        .w_full()
                        .h_full()
                        .into_any_element()
                } else {
                    div().child(format!("Page {}", index + 1)).into_any_element()
                }),
        );
        row.child(div().child(format!("{}", index + 1)))
    }

}

fn image_from_raster(raster: &Raster) -> Arc<gpui::RenderImage> {
    let row_bytes = raster.width * 4;
    let mut bytes = vec![0u8; raster.width * raster.height * 4];
    for y in 0..raster.height {
        let src = y * raster.stride as usize;
        let dst = y * row_bytes;
        let count = (raster.stride as usize).min(row_bytes);
        bytes[dst..dst + count].copy_from_slice(&raster.pixels[src..src + count]);
    }
    let image = image::RgbaImage::from_raw(raster.width as u32, raster.height as u32, bytes)
        .expect("raster buffer size");
    Arc::new(gpui::RenderImage::new(vec![image::Frame::new(image)]))
}
