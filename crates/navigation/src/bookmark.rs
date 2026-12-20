//! Navigation tab implementation; mirrors one Swift child controller.

use super::{NavColors, NavigationEvent};
use gpui::{
    div, px, InteractiveElement, IntoElement, ParentElement, Pixels, StatefulInteractiveElement,
    Styled,
};
use gpui::{AppContext, Context};

impl super::NavigationPanelState {
    pub(crate) fn load_user_bookmarks(&mut self, cx: &mut Context<Self>) {
        let future = self.actor.user_bookmarks();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(items)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut Self, _| panel.user_bookmarks = items);
                }
            }
        })
        .detach();
    }

    pub(crate) fn render_bookmarks(
        &self,
        cx: &Context<Self>,
        colors: &NavColors,
        height: Pixels,
    ) -> gpui::AnyElement {
        let query = self.bookmark_query.to_lowercase();
        let bookmarks: Vec<_> = self
            .user_bookmarks
            .iter()
            .filter(|item| query.is_empty() || item.title.to_lowercase().contains(&query))
            .collect();
        if bookmarks.is_empty() {
            // Center the empty state in the area below the search field.
            return div()
                .h(height)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(colors.muted)
                .child(if self.user_bookmarks.is_empty() {
                    "No Bookmarks"
                } else {
                    "No Matches"
                })
                .into_any_element();
        }
        let mut rows = Vec::new();
        for item in bookmarks {
            let page = item.page.map(|p| p.0 as usize);
            let label = format!("{} — p.{}", item.title, page.map(|p| p + 1).unwrap_or(0));
            rows.push(
                div()
                    .id(("bookmark-row", page.unwrap_or(usize::MAX)))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(colors.text)
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.hover))
                    .child(label)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(page) = page {
                            cx.emit(NavigationEvent::SelectPage(page));
                        }
                    })),
            );
        }
        div()
            .id("bookmark-list")
            .w_full()
            .h(height)
            .overflow_y_scroll()
            .pt(px(8.))
            .children(rows)
            .into_any_element()
    }
}
