//! Outline tab: send-safe PDF outline tree and click-to-navigate.

use super::NavColors;
use arc_pdf_engine::OutlineNode;
use arc_pdf_viewer::PdfiumActor;
use gpui::{
    div, px, AppContext, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
};

pub struct OutlinePanel {
    nodes: Vec<OutlineNode>,
}

impl OutlinePanel {
    pub fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    pub fn load(&mut self, actor: PdfiumActor, cx: &mut Context<super::NavigationPanelController>) {
        let future = actor.outline();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(nodes)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut super::NavigationPanelController, _| {
                        panel.outline.nodes = nodes;
                    });
                }
            }
        })
        .detach();
    }

    pub fn render(
        &self,
        cx: &Context<super::NavigationPanelController>,
        query: &str,
        colors: &NavColors,
    ) -> gpui::AnyElement {
        let mut rows = Vec::new();
        collect_rows(&self.nodes, 0, query, colors, &mut rows, cx);
        let list = if rows.is_empty() {
            div()
                .h(px(140.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(colors.muted)
                .child(if query.is_empty() { "No Outlines" } else { "No Matches" })
                .into_any_element()
        } else {
            div()
                .id("outline-list")
                .size_full()
                .overflow_y_scroll()
                .pt(px(8.))
                .children(rows)
                .into_any_element()
        };
        list
    }
}

fn collect_rows(
    nodes: &[OutlineNode],
    depth: usize,
    query: &str,
    colors: &NavColors,
    rows: &mut Vec<gpui::AnyElement>,
    cx: &Context<super::NavigationPanelController>,
) {
    for node in nodes {
        let title = node.title.clone();
        let page = node.page;
        let y = node.destination_y;
        let matches = query.is_empty()
            || title.to_lowercase().contains(&query.to_lowercase());
        if matches {
            let row_id = ("outline-row", rows.len());
            rows.push(
                div()
                    .id(row_id)
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .pl(px(5.0 + depth as f32 * 13.0))
                    .pr(px(8.))
                    .text_size(px(12.))
                    .text_color(colors.text)
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.hover))
                    .child(title)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(page) = page {
                            cx.emit(super::NavigationEvent::SelectPageWithOffset {
                                page: page.0 as usize,
                                y,
                            });
                        }
                    }))
                    .into_any_element(),
            );
        }
        collect_rows(&node.children, depth + 1, query, colors, rows, cx);
    }
}
