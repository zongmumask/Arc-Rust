//! Navigation tab implementation; mirrors one Swift child controller.

use super::NavigationEvent;
use gpui::{AppContext, Context};
use gpui::{div, px, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled};

impl super::NavigationPanelController {
    pub(crate) fn load_annotations(&mut self, cx: &mut Context<Self>) {
        let future = self.actor.annotations();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(items)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut Self, _| panel.annotations = items);
                }
            }
        })
        .detach();
    }

    pub(crate) fn render_annotations(&self, cx: &Context<Self>) -> gpui::AnyElement {
        if self.annotations.is_empty() {
            return div().child("No Annotations").into_any_element();
        }
        let mut rows = Vec::new();
        for item in &self.annotations {
            let page = item.page.0 as usize;
            let index = item.index;
            let subtype = item.subtype;
            let rect = item.rect;
            let label = format!("p.{} {:?}: {}", page + 1, item.subtype, item.contents);
            rows.push(
                div()
                    .id(format!("annotation-row-{page}-{index}"))
                    .py(px(4.))
                    .px(px(8.))
                    .text_sm()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |_, event: &gpui::ClickEvent, _, cx| {
                        cx.emit(NavigationEvent::SelectAnnotation {
                            page,
                            index,
                            preserve_session: event.modifiers().platform,
                            subtype,
                            rect,
                        });
                        cx.emit(NavigationEvent::SelectPage(page));
                    })),
            );
        }
        div().id("annotation-list").size_full().overflow_y_scroll().children(rows).into_any_element()
    }

}
