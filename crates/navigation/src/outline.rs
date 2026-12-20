//! Outline tab: macOS-style PDF outline tree with click-to-navigate.

use super::NavColors;
use arc_pdf_model::PageId;
use arc_pdf_worker::PdfiumActor;
use arc_pdfium::OutlineNode;
use gpui::{
    div, px, radians, svg, AppContext, Context, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, StatefulInteractiveElement, Styled, Transformation,
    Window,
};
use std::collections::HashSet;

type NodePath = Vec<usize>;

const OUTLINE_ARROW_SVG: &[u8] = include_bytes!("../../../assets/svg/arrow.svg");

#[derive(Clone)]
struct OutlineRow {
    path: NodePath,
    title: String,
    depth: usize,
    page: Option<PageId>,
    y: f32,
    has_children: bool,
    expanded: bool,
    matches: bool,
}

pub struct OutlinePanel {
    nodes: Vec<OutlineNode>,
    collapsed: HashSet<NodePath>,
    selected: Option<NodePath>,
}

impl OutlinePanel {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            collapsed: HashSet::new(),
            selected: None,
        }
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.collapsed.clear();
        self.selected = None;
    }

    pub fn load(&mut self, actor: PdfiumActor, cx: &mut Context<super::NavigationPanelState>) {
        let future = actor.outline();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(nodes)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut super::NavigationPanelState, _| {
                        panel.outline.nodes = nodes;
                        panel.outline.collapsed.clear();
                        panel.outline.selected = None;
                    });
                }
            }
        })
        .detach();
    }

    pub fn render(
        &mut self,
        cx: &mut Context<super::NavigationPanelState>,
        query: &str,
        colors: &NavColors,
        focus: &FocusHandle,
        height: Pixels,
    ) -> gpui::AnyElement {
        let query_lower = query.to_lowercase();
        let mut rows = Vec::new();
        collect_rows(
            &self.nodes,
            &mut Vec::new(),
            0,
            &query_lower,
            &self.collapsed,
            &mut rows,
        );

        if rows.is_empty() {
            // Center the empty state in the area below the search field.
            return div()
                .h(height)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(colors.muted)
                .child(if query.is_empty() {
                    "No Outlines"
                } else {
                    "No Matches"
                })
                .into_any_element();
        }

        let rows_meta = rows.clone();
        let focus_handle = focus.clone();
        let searching = !query.is_empty();
        let row_elements = rows
            .into_iter()
            .map(|row| {
                let path = row.path.clone();
                let is_selected = self.selected.as_ref() == Some(&path);
                let chevron_focus = focus_handle.clone();
                let chevron_path = path.clone();
                let chevron_id = format!("{}-chevron", row_element_id(&path));
                let row_focus = focus_handle.clone();
                let row_path = path.clone();
                let page = row.page;
                let y = row.y;
                let text_color = if searching && row.matches {
                    colors.accent
                } else {
                    colors.text
                };
                let background = if is_selected {
                    colors.hover
                } else {
                    gpui::hsla(0., 0., 0., 0.)
                };

                div()
                    .id(row_element_id(&path))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .mx(px(10.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .bg(background)
                    .text_size(px(12.))
                    .text_color(text_color)
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.hover))
                    .child(if row.has_children {
                        div()
                            .id(chevron_id)
                            .w(px(14.))
                            .flex_none()
                            .text_color(colors.muted)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                window.focus(&chevron_focus, cx);
                                let outline = &mut this.outline;
                                if !outline.collapsed.remove(&chevron_path) {
                                    outline.collapsed.insert(chevron_path.clone());
                                }
                                outline.selected = Some(chevron_path.clone());
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .data(OUTLINE_ARROW_SVG)
                                    .size(px(14.))
                                    .text_color(colors.muted)
                                    .with_transformation(if row.expanded {
                                        Transformation::default()
                                    } else {
                                        Transformation::rotate(radians(
                                            -std::f32::consts::FRAC_PI_2,
                                        ))
                                    }),
                            )
                            .into_any_element()
                    } else {
                        div().w(px(14.)).flex_none().into_any_element()
                    })
                    .child(
                        div()
                            .pl(px(row.depth as f32 * 13.0))
                            .min_w(px(0.))
                            .flex_1()
                            .child(row.title),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&row_focus, cx);
                        this.outline.selected = Some(row_path.clone());
                        if let Some(page) = page {
                            cx.emit(super::NavigationEvent::SelectPageWithOffset {
                                page: page.0 as usize,
                                y,
                            });
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .id("outline-list")
            .w_full()
            .h(height)
            .overflow_y_scroll()
            .track_focus(&focus_handle)
            .pt(px(8.))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                handle_key(this, event, window, &rows_meta, &focus_handle, cx);
            }))
            .children(row_elements)
            .into_any_element()
    }
}

fn handle_key(
    this: &mut super::NavigationPanelState,
    event: &KeyDownEvent,
    window: &mut Window,
    rows: &[OutlineRow],
    focus: &FocusHandle,
    cx: &mut Context<super::NavigationPanelState>,
) {
    let key = event.keystroke.key.as_str();
    if !matches!(key, "up" | "down" | "left" | "right" | "enter") {
        return;
    }
    window.focus(focus, cx);
    if rows.is_empty() {
        return;
    }

    let current = this
        .outline
        .selected
        .as_ref()
        .and_then(|path| rows.iter().position(|row| &row.path == path))
        .unwrap_or(0);
    let row = &rows[current];

    match key {
        "up" => {
            this.outline.selected = Some(rows[current.saturating_sub(1)].path.clone());
        }
        "down" => {
            let next = (current + 1).min(rows.len() - 1);
            this.outline.selected = Some(rows[next].path.clone());
        }
        "right" => {
            if row.has_children && !row.expanded {
                this.outline.collapsed.remove(&row.path);
            } else if current + 1 < rows.len() {
                this.outline.selected = Some(rows[current + 1].path.clone());
            }
        }
        "left" => {
            if row.has_children && row.expanded {
                this.outline.collapsed.insert(row.path.clone());
            } else if row.path.len() > 1 {
                this.outline.selected = Some(row.path[..row.path.len() - 1].to_vec());
            }
        }
        "enter" => {
            if let Some(page) = row.page {
                cx.emit(super::NavigationEvent::SelectPageWithOffset {
                    page: page.0 as usize,
                    y: row.y,
                });
            }
        }
        _ => unreachable!(),
    }

    cx.stop_propagation();
    cx.notify();
}

fn collect_rows(
    nodes: &[OutlineNode],
    path: &mut NodePath,
    depth: usize,
    query: &str,
    collapsed: &HashSet<NodePath>,
    rows: &mut Vec<OutlineRow>,
) {
    for (index, node) in nodes.iter().enumerate() {
        path.push(index);
        let matches = query.is_empty() || node.title.to_lowercase().contains(query);
        let include = matches
            || (!query.is_empty()
                && node
                    .children
                    .iter()
                    .any(|child| subtree_matches(child, query)));
        if include {
            // Search shows the full ancestor chain so matches keep their place.
            let expanded = query.is_empty() || !collapsed.contains(path.as_slice());
            rows.push(OutlineRow {
                path: path.clone(),
                title: node.title.clone(),
                depth,
                page: node.page,
                y: node.destination_y,
                has_children: !node.children.is_empty(),
                expanded,
                matches,
            });
            if expanded {
                collect_rows(&node.children, path, depth + 1, query, collapsed, rows);
            }
        }
        path.pop();
    }
}

fn subtree_matches(node: &OutlineNode, query: &str) -> bool {
    node.title.to_lowercase().contains(query)
        || node
            .children
            .iter()
            .any(|child| subtree_matches(child, query))
}

fn row_element_id(path: &[usize]) -> String {
    let suffix = path
        .iter()
        .map(|index| index.to_string())
        .collect::<Vec<_>>()
        .join(".");
    format!("outline-row-{suffix}")
}
