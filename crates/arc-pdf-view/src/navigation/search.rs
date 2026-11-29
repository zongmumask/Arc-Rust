//! Navigation tab implementation; mirrors one Swift child controller.

use super::NavigationEvent;
use gpui::{AppContext, Context};
use gpui::{div, px, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled};

impl super::NavigationPanelController {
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

    pub(crate) fn render_search(&self, cx: &Context<Self>) -> gpui::AnyElement {
        let query = self.search_query.clone();
        let rows = self
            .search_hits
            .iter()
            .map(|hit| {
                let page = hit.page.0 as usize;
                let snippet = hit.snippet.clone();
                let rect = hit.rect;
                div()
                    .id(format!("search-row-{}-{}", page, hit.start))
                    .py(px(4.))
                    .px(px(8.))
                    .text_sm()
                    .cursor_pointer()
                    .child(format!("p.{} {}", page + 1, snippet))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(NavigationEvent::SearchHighlight { page, rect });
                    }))
            })
            .collect::<Vec<_>>();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("search-field")
                    .p(px(8.))
                    .child(format!("Search: {} ({} hits)", query, self.search_hits.len()))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        let mut changed = false;
                        if event.keystroke.key == "Backspace" {
                            this.search_query.pop();
                            changed = true;
                        } else if let Some(ch) = &event.keystroke.key_char {
                            this.search_query.push_str(ch);
                            changed = true;
                        }
                        if changed {
                            this.run_search(cx);
                        }
                    }))
                    .track_focus(&self.focus),
            )
            .child(div().id("search-results").flex_1().overflow_y_scroll().children(rows))
            .into_any_element()
    }

}
