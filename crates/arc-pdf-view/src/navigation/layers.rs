//! Navigation tab implementation; mirrors one Swift child controller.

use super::NavigationEvent;
use gpui::{AppContext, Context};
use gpui::{div, px, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled};

impl super::NavigationPanelController {
    pub(crate) fn load_layers(&mut self, cx: &mut Context<Self>) {
        let future = self.actor.layers();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(items)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut Self, _| panel.layers = items);
                }
            }
        })
        .detach();
    }

    pub(crate) fn render_layers(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        rows.push(div().py(px(4.)).px(px(8.)).child("General").into_any_element());
        for (index, layer) in self.layers.iter().enumerate() {
            let name = layer.name.clone();
            let visible = layer.visible;
            let label = format!("{} {}", if visible { "◉" } else { "○" }, name);
            rows.push(
                div()
                    .id(("layer-row", index))
                    .py(px(4.))
                    .px(px(8.))
                    .text_sm()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(NavigationEvent::ToggleLayer {
                            index,
                            visible: !visible,
                        });
                    }))
                    .into_any_element(),
            );
        }
        div().id("layer-list").size_full().overflow_y_scroll().children(rows).into_any_element()
    }

}
