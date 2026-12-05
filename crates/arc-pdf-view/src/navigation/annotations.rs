//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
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

    pub(crate) fn render_annotations(
        &self,
        cx: &Context<Self>,
        colors: &NavColors,
    ) -> gpui::AnyElement {
        let query = self.annotation_query.to_lowercase();
        let annotations: Vec<_> = self
            .annotations
            .iter()
            .filter(|item| {
                query.is_empty()
                    || item.contents.to_lowercase().contains(&query)
                    || format!("{:?}", item.subtype).to_lowercase().contains(&query)
            })
            .collect();
        if annotations.is_empty() {
            return div()
                .h(px(100.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(colors.muted)
                .child(if self.annotations.is_empty() {
                    "No Annotations"
                } else {
                    "No Matches"
                })
                .into_any_element();
        }
        let mut rows = Vec::new();
        for item in annotations {
            let page = item.page.0 as usize;
            let index = item.index;
            let subtype = item.subtype;
            let rect = item.rect;
            let label = format!("p.{} {:?}: {}", page + 1, item.subtype, item.contents);
            rows.push(
                div()
                    .id(format!("annotation-row-{page}-{index}"))
                    .mx(px(10.))
                    .my(px(3.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(colors.surface)
                    .border_1()
                    .border_color(colors.border)
                    .text_size(px(12.))
                    .text_color(colors.text)
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.hover).border_color(colors.accent))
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
        div()
            .id("annotation-list")
            .size_full()
            .overflow_y_scroll()
            .pt(px(20.))
            .children(rows)
            .into_any_element()
    }

}
