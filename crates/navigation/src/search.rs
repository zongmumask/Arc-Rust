//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use gpui::{AppContext, Context};
use gpui::{div, px, InteractiveElement, IntoElement, ParentElement, Pixels, StatefulInteractiveElement, Styled};

impl super::NavigationPanelState {
    pub(crate) fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_query.clone();
        if query.trim().is_empty() {
            self.search_hits.clear();
            cx.notify();
            return;
        }
        let future = self.actor.search(query);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(hits)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut Self, _| panel.search_hits = hits);
                }
            }
        })
        .detach();
    }

    pub(crate) fn render_search(
        &self,
        cx: &Context<Self>,
        colors: &NavColors,
        height: Pixels,
    ) -> gpui::AnyElement {
        let rows = self
            .search_hits
            .iter()
            .map(|hit| {
                let page = hit.page.0 as usize;
                let snippet = hit.snippet.clone();
                let rect = hit.rect;
                div()
                    .id(format!("search-row-{}-{}", page, hit.start))
                    .mx(px(10.))
                    .mb(px(4.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(4.))
                    .bg(colors.surface)
                    .text_size(px(12.))
                    .text_color(colors.text)
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.hover))
                    .child(format!("p.{} {}", page + 1, snippet))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(NavigationEvent::SearchHighlight { page, rect });
                    }))
            })
            .collect::<Vec<_>>();
        let results = if rows.is_empty() {
            div()
                .h(px(100.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(colors.muted)
                .child("No Results Found")
                .into_any_element()
        } else {
            div()
                .id("search-results")
                .w_full()
                .h(height)
                .overflow_y_scroll()
                .pt(px(20.))
                .children(rows)
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(results)
            .into_any_element()
    }

}
