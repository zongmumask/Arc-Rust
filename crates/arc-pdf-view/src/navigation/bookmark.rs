//! Navigation tab implementation; mirrors one Swift child controller.

use super::NavigationEvent;
use gpui::{AppContext, Context};
use gpui::{div, px, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled};

impl super::NavigationPanelController {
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

    pub(crate) fn render_bookmarks(&self, cx: &Context<Self>) -> gpui::AnyElement {
        if self.user_bookmarks.is_empty() {
            return div().child("No Bookmarks").into_any_element();
        }
        let mut rows = Vec::new();
        for item in &self.user_bookmarks {
            let page = item.page.map(|p| p.0 as usize);
            let label = format!("{} — p.{}", item.title, page.map(|p| p + 1).unwrap_or(0));
            rows.push(
                div()
                    .id(("bookmark-row", page.unwrap_or(usize::MAX)))
                    .py(px(4.))
                    .px(px(8.))
                    .text_sm()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(page) = page {
                            cx.emit(NavigationEvent::SelectPage(page));
                        }
                    })),
            );
        }
        div().id("bookmark-list").size_full().overflow_y_scroll().children(rows).into_any_element()
    }

}
