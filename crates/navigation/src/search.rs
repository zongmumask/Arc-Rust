//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use gpui::{
    div, px, InteractiveElement, IntoElement, ParentElement, Pixels, StatefulInteractiveElement,
    Styled,
};
use gpui::{AppContext, Context};
use std::time::Duration;

/// Mirrors Swift `controlTextDidChange`: search starts 0.5s after the last key.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(500);

impl super::NavigationPanelState {
    pub(crate) fn run_search(&mut self, cx: &mut Context<Self>) {
        self.run_search_after(SEARCH_DEBOUNCE, cx);
    }

    /// Return in the field searches immediately (Swift `startSearch`).
    pub(crate) fn run_search_now(&mut self, cx: &mut Context<Self>) {
        self.run_search_after(Duration::ZERO, cx);
    }

    fn run_search_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        let query = self.search_query.clone();
        if query.trim().is_empty() {
            self.search_hits.clear();
            cx.notify();
            return;
        }
        let actor = self.actor.clone();
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            // Drop work superseded by newer keystrokes, as Swift's
            // `searchGeneration` guard does.
            let stale = this.upgrade().is_none_or(|handle| {
                cx.read_entity(&handle, |panel: &Self, _| {
                    panel.search_generation != generation || panel.search_query != query
                })
            });
            if stale {
                return;
            }
            let future = actor.search(query);
            if let Ok(Ok(hits)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut Self, cx| {
                        if panel.search_generation == generation {
                            panel.search_hits = hits;
                            cx.notify();
                        }
                    });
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
            // Center the empty state in the area below the search field.
            div()
                .h(height)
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
