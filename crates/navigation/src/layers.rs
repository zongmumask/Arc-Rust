//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use gpui::{
    div, px, InteractiveElement, IntoElement, ParentElement, Pixels, StatefulInteractiveElement,
    Styled,
};
use gpui::{AppContext, Context};

impl super::NavigationPanelState {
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

    pub(crate) fn render_layers(
        &self,
        cx: &Context<Self>,
        colors: &NavColors,
        height: Pixels,
    ) -> gpui::AnyElement {
        let selected = self.layers.len().saturating_sub(1);
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for (index, layer) in self.layers.iter().enumerate() {
            let name = layer.name.clone();
            let visible = layer.visible;
            let active = index == selected;
            rows.push(
                div()
                    .id(("layer-row", index))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .bg(if active {
                        colors.accent
                    } else {
                        colors.segmented_bg
                    })
                    .text_size(px(13.))
                    .text_color(if active {
                        gpui::Hsla::from(gpui::rgb(0xFFFFFF))
                    } else {
                        colors.text
                    })
                    .cursor_pointer()
                    .child(if visible { "◉" } else { "○" }.to_string())
                    .child(name)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(NavigationEvent::ToggleLayer {
                            index,
                            visible: !visible,
                        });
                    }))
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            return div()
                .w_full()
                .h(height)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(colors.muted)
                .child("No layers yet")
                .into_any_element();
        }
        div()
            .id("layer-list")
            .w_full()
            .h(height)
            .overflow_y_scroll()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(rows)
            .into_any_element()
    }
}
