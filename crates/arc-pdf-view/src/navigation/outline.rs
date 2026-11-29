//! Outline tab: send-safe PDF outline tree and click-to-navigate.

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

    pub fn render(&self, cx: &Context<super::NavigationPanelController>) -> gpui::AnyElement {
        let mut rows = Vec::new();
        collect_rows(&self.nodes, 0, &mut rows, cx);
        if rows.is_empty() {
            return div().child("No Outlines").into_any_element();
        }
        div().id("outline-list").size_full().overflow_y_scroll().children(rows).into_any_element()
    }
}

fn collect_rows(
    nodes: &[OutlineNode],
    depth: usize,
    rows: &mut Vec<gpui::AnyElement>,
    cx: &Context<super::NavigationPanelController>,
) {
    for node in nodes {
        let title = node.title.clone();
        let page = node.page;
        let y = node.destination_y;
        let row_id = ("outline-row", rows.len());
        rows.push(
            div()
                .id(row_id)
                .pl(px(8.0 + depth as f32 * 13.0))
                .py(px(3.0))
                .text_sm()
                .cursor_pointer()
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
        collect_rows(&node.children, depth + 1, rows, cx);
    }
}
