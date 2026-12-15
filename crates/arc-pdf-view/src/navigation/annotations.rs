//! Navigation tab implementation for the annotation list.
//!
//! Mirrors Arc-macOS `AnnotsViewController`: page groups, five row styles,
//! page-scoped selection, search, export, and 100pt previews.

use super::{NavColors, NavigationEvent};
use arc_pdf_core::{PageId, Rect, Vec2};
use arc_pdf_engine::{
    AnnotationSnapshot, AnnotationSubtype, AnnotationVectorSnapshot, AppearancePath, PathOp, Rgb,
};
use arc_pdf_runtime::RenderGuard;
use gpui::{
    canvas, div, img, px, radians, svg, AnimationExt, AnyElement, AppContext, ClickEvent, Context,
    FillOptions, FillRule, ImageSource, InteractiveElement, IntoElement, LineCap, LineJoin,
    ObjectFit, ParentElement, Path, PathBuilder, PathStyle, Pixels, Point, RenderImage,
    SpringAnimation, SpringConfig, Styled, StyledImage, StatefulInteractiveElement, StrokeOptions,
    Transformation, Window,
};
use std::path::PathBuf;
use std::sync::Arc;

const ICON_NOTE: &[u8] = include_bytes!("../../../../assets/svg/markup_note.svg");
const ICON_HIGHLIGHT: &[u8] = include_bytes!("../../../../assets/svg/markup_highlight.svg");
const ICON_UNDERLINE: &[u8] = include_bytes!("../../../../assets/svg/markup_underline.svg");
const ICON_SQUIGGLY: &[u8] = include_bytes!("../../../../assets/svg/markup_squiggly.svg");
const ICON_STRIKEOUT: &[u8] = include_bytes!("../../../../assets/svg/markup_strikeout.svg");
const ICON_PEN: &[u8] = include_bytes!("../../../../assets/svg/markup_pen.svg");
const ICON_HIGHLIGHTER: &[u8] = include_bytes!("../../../../assets/svg/markup_highlighter.svg");
const ICON_STAMP: &[u8] = include_bytes!("../../../../assets/svg/stamp.svg");
const ICON_CIRCLE: &[u8] = include_bytes!("../../../../assets/svg/shape_circle.svg");
const ICON_RECTANGLE: &[u8] = include_bytes!("../../../../assets/svg/shape_rectangle.svg");
const ICON_LINE: &[u8] = include_bytes!("../../../../assets/svg/shape_line.svg");
const ICON_ARROW: &[u8] = include_bytes!("../../../../assets/svg/shape_arrow.svg");
const ICON_EXPORT: &[u8] = include_bytes!("../../../../assets/svg/export.svg");
const ICON_SECTION_CHEVRON: &[u8] =
    include_bytes!("../../../../assets/svg/section_chevron_down.svg");

/// Near-critically damped spring for section expand/collapse.
const ANNOT_GROUP_SPRING: SpringConfig = SpringConfig::new(420.0, 42.0, 1.0);
/// Shared by the header layout and the selection scroll-position estimate.
const ANNOT_HEADER_HEIGHT: f32 = 36.0;

/// Stable identity used by selection state and preview caches.
pub(crate) type AnnotationKey = (usize, usize);

/// A preview rendered off the PDFium worker for one annotation row.
#[derive(Clone)]
pub(crate) enum AnnotationPreview {
    Image(Arc<RenderImage>),
    Vector(Arc<AnnotationVectorSnapshot>),
}

#[derive(Clone)]
struct AnnotationGroup {
    page: usize,
    expanded: bool,
    annots: Vec<AnnotationSnapshot>,
}

#[derive(Clone, Copy)]
enum ExportFormat {
    Text,
    Html,
    Markdown,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Html => "html",
            Self::Markdown => "md",
        }
    }
}

impl super::NavigationPanelState {
    pub(crate) fn load_annotations(&mut self, cx: &mut Context<Self>) {
        let future = self.actor.annotations();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(items)) = future.await {
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |panel: &mut Self, _| {
                        panel.annotations = items;
                        panel.annotation_previews.clear();
                        panel.annotation_preview_inflight.clear();
                    });
                }
            }
        })
        .detach();
    }

    fn filtered_annotation_groups(&self) -> Vec<AnnotationGroup> {
        let needle = fold_text(self.annotation_query.trim());
        let mut groups: Vec<AnnotationGroup> = Vec::new();
        for item in &self.annotations {
            if !needle.is_empty() {
                let haystack = fold_text(&format!(
                    "{} {} {}",
                    item.title, item.contents, item.markup_text
                ));
                if !haystack.contains(&needle) {
                    continue;
                }
            }
            let page = item.page.0 as usize;
            if let Some(group) = groups.iter_mut().find(|group| group.page == page) {
                group.annots.push(item.clone());
            } else {
                groups.push(AnnotationGroup {
                    page,
                    expanded: !self.annotation_expanded.contains(&page),
                    annots: vec![item.clone()],
                });
            }
        }
        groups
    }

    fn request_annotation_preview(
        &mut self,
        key: AnnotationKey,
        subtype: AnnotationSubtype,
        rect: Rect,
        cx: &mut Context<Self>,
    ) {
        if self.annotation_previews.contains_key(&key)
            || self.annotation_preview_inflight.contains(&key)
        {
            return;
        }
        self.annotation_preview_inflight.insert(key);
        let actor = self.actor.clone();
        let future = match subtype {
            AnnotationSubtype::Stamp => {
                let scale = (1600.0 / rect.size.width.max(rect.size.height).max(1.0)).min(2.0);
                let future = actor.render_annotation(
                    PageId(key.0 as u32),
                    key.1,
                    scale.max(0.25),
                    RenderGuard::new(true),
                );
                cx.spawn(async move |this, cx| {
                    let result = future.await;
                    if let Some(this) = this.upgrade() {
                        cx.update_entity(&this, |panel: &mut Self, cx| {
                            panel.annotation_preview_inflight.remove(&key);
                            if let Ok(Ok(Some(raster))) = result {
                                panel.annotation_previews.insert(
                                    key,
                                    AnnotationPreview::Image(crate::page_view::image_from_raster(
                                        &raster,
                                    )),
                                );
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
                return;
            }
            AnnotationSubtype::Ink
            | AnnotationSubtype::Line
            | AnnotationSubtype::Square
            | AnnotationSubtype::Circle
            | AnnotationSubtype::Polygon
            | AnnotationSubtype::PolyLine => {
                actor.annotation_geometry(PageId(key.0 as u32), key.1)
            }
            _ => {
                self.annotation_preview_inflight.remove(&key);
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let result = future.await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |panel: &mut Self, cx| {
                    panel.annotation_preview_inflight.remove(&key);
                    match result {
                        Ok(Ok(Some(geometry))) => {
                            let ink_strokes = match &geometry.geometry {
                                arc_pdf_engine::VectorGeometry::Ink { strokes, .. } => {
                                    Some(strokes.len())
                                }
                                _ => None,
                            };
                            log::debug!(
                                "[annotation-list] preview geometry key={:?} subtype={:?} ink_strokes={:?}",
                                key,
                                subtype,
                                ink_strokes
                            );
                            panel
                                .annotation_previews
                                .insert(key, AnnotationPreview::Vector(Arc::new(geometry)));
                        }
                        Ok(Ok(None)) => log::debug!(
                            "[annotation-list] preview geometry missing key={:?} subtype={:?}",
                            key,
                            subtype
                        ),
                        Ok(Err(error)) => log::debug!(
                            "[annotation-list] preview geometry failed key={:?} subtype={:?}: {}",
                            key,
                            subtype,
                            error
                        ),
                        Err(error) => log::debug!(
                            "[annotation-list] preview geometry channel failed key={:?} subtype={:?}: {:?}",
                            key,
                            subtype,
                            error
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Keep the list selection visible when the page side changes selection,
    /// matching Swift's `scrollToItems(at: .nearestVerticalEdge)`.
    fn ensure_selected_annotation_visible(
        &self,
        window: &Window,
        groups: &[AnnotationGroup],
        width: f32,
        height: Pixels,
    ) {
        let Some(target) = self.selected_annotation else {
            return;
        };
        let mut y = 0.0f32;
        for group in groups {
            y += ANNOT_HEADER_HEIGHT;
            if !group.expanded {
                continue;
            }
            for item in &group.annots {
                let row_height = annotation_row_height(window, item, width);
                if (group.page, item.index) == target {
                    // GPUI reports a negative Y offset when scrolled down, so
                    // work in positive document-space scroll-top here and
                    // negate it again when setting the offset.
                    let current = -self.annotation_scroll_handle.offset().y.as_f32();
                    let viewport = height.as_f32();
                    let next = if y < current {
                        y
                    } else if y + row_height > current + viewport {
                        y + row_height - viewport
                    } else {
                        current
                    };
                    if (next - current).abs() > 0.5 {
                        self.annotation_scroll_handle
                            .set_offset(gpui::point(px(0.), px(-next.max(0.))));
                    }
                    return;
                }
                y += row_height;
            }
        }
    }

    fn export_annotations(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        self.annotation_export_open = false;
        let groups = self.filtered_annotation_groups();
        let content = export_payload(format, &groups);
        if content.is_empty() {
            return;
        }
        let suggested = format!("Annotations.{}", format.extension());
        let directory = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let prompt = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |_, _| {
            if let Ok(Ok(Some(path))) = prompt.await {
                let _ = std::fs::write(path, content);
            }
        })
        .detach();
    }

    pub(crate) fn render_annotations(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        colors: &NavColors,
        height: Pixels,
    ) -> AnyElement {
        let groups = self.filtered_annotation_groups();
        let width = self.sidebar_width.as_f32() - 20.0;
        // Scrolling itself triggers a render in GPUI, so only move the scroll
        // offset when selection actually changed. Otherwise the selected row
        // keeps pinning the viewport and the list cannot reach either end.
        if std::mem::take(&mut self.pending_annotation_scroll) {
            self.ensure_selected_annotation_visible(window, &groups, width, height);
        }
        for group in &groups {
            if !group.expanded {
                continue;
            }
            for item in &group.annots {
                self.request_annotation_preview(
                    (group.page, item.index),
                    item.subtype,
                    item.rect,
                    cx,
                );
            }
        }

        let empty = groups.is_empty();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(self.render_annotation_search(colors, cx));
        if empty {
            children.push(
                div()
                    .h(height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if self.annotation_query.trim().is_empty() {
                        "No Annotations"
                    } else {
                        "No Matches"
                    })
                    .into_any_element(),
            );
        } else {
            let width = self.sidebar_width.as_f32() - 20.0;
            let mut group_elements = Vec::new();
            for group in groups {
                group_elements.push(self.render_annotation_group(window, group, width, colors, cx));
            }
            children.push(
                div()
                    .id("annotation-list")
                    .w_full()
                    .h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.annotation_scroll_handle)
                    .children(group_elements)
                    .into_any_element(),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .children(children)
            .into_any_element()
    }

    fn render_annotation_search(&self, colors: &NavColors, cx: &Context<Self>) -> AnyElement {
        let query = self.annotation_query.clone();
        let menu_open = self.annotation_export_open;
        let mut header = div()
            .relative()
            .h(px(28.))
            .mx(px(10.))
            .mt(px(10.))
            .mb(px(20.))
            .flex()
            .items_center()
            .child(
                div()
                    .id("annotation-search")
                    .h(px(28.))
                    .flex_1()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface)
                    .text_size(px(12.))
                    .text_color(if query.is_empty() {
                        colors.muted
                    } else {
                        colors.text
                    })
                    .child(if query.is_empty() {
                        "Search Annotations".to_string()
                    } else {
                        query.clone()
                    })
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        let changed = if event.keystroke.key == "Backspace" {
                            this.annotation_query.pop().is_some()
                        } else if let Some(ch) = event
                            .keystroke
                            .key_char
                            .as_ref()
                            .and_then(|s| s.chars().next())
                        {
                            this.annotation_query.push(ch);
                            true
                        } else {
                            false
                        };
                        if changed {
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .id("annotation-export")
                    .ml(px(6.))
                    .w(px(26.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(colors.annot_hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.annotation_export_open = !this.annotation_export_open;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .data(ICON_EXPORT)
                            .size(px(18.))
                            .text_color(colors.muted),
                    ),
            );
        if menu_open {
            header = header.child(self.render_export_menu(colors, cx));
        }
        header.into_any_element()
    }

    fn render_export_menu(&self, colors: &NavColors, cx: &Context<Self>) -> AnyElement {
        let mut items: Vec<AnyElement> = Vec::new();
        for (label, format) in [
            ("Export Annotations as…", None),
            ("Text", Some(ExportFormat::Text)),
            ("HTML", Some(ExportFormat::Html)),
            ("Markdown", Some(ExportFormat::Markdown)),
        ] {
            if let Some(format) = format {
                items.push(
                    div()
                        .w(px(150.))
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .text_color(colors.text)
                        .id(format!("annotation-export-{}", format.extension()))
                        .cursor_pointer()
                        .hover(move |d| d.bg(colors.annot_hover))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.export_annotations(format, cx);
                        }))
                        .child(label)
                        .into_any_element(),
                );
            } else {
                items.push(
                    div()
                        .w(px(150.))
                        .px(px(10.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .text_color(colors.muted)
                        .child(label)
                        .into_any_element(),
                );
            }
        }
        div()
            .absolute()
            .top(px(30.))
            .right(px(0.))
            .w(px(150.))
            .rounded(px(6.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .children(items)
            .into_any_element()
    }

    fn render_annotation_group(
        &self,
        window: &Window,
        group: AnnotationGroup,
        width: f32,
        colors: &NavColors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let page = group.page;
        let expanded = group.expanded;
        // Height must follow the rows. `size_full()` gave every group a full
        // viewport height (blank gaps between sections) and shrank rows when a
        // group was taller than the viewport (items overlapping the next header).
        let column = div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(("annotation-header", page))
                    .relative()
                    .w_full()
                    .h(px(ANNOT_HEADER_HEIGHT))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.annotation_expanded.remove(&page) {
                            // Page starts expanded; a missing entry is expanded.
                        } else {
                            this.annotation_expanded.insert(page);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.text)
                            .child(format!("Page {}", page + 1)),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .min_w(px(30.))
                            .text_right()
                            .text_size(px(11.))
                            .text_color(colors.text)
                            .child(group.annots.len().to_string()),
                    )
                    .child(
                        svg()
                            .data(ICON_SECTION_CHEVRON)
                            .size(px(14.))
                            .text_color(colors.text)
                            .with_spring(
                                ("annotation-section-chevron", page),
                                SpringAnimation::new(ANNOT_GROUP_SPRING)
                                    .to(if expanded { 0.0_f32 } else { 1.0 }),
                                move |chevron, progress| {
                                    chevron.with_transformation(Transformation::rotate(
                                        radians(
                                            -std::f32::consts::FRAC_PI_2
                                                * progress.clamp(0.0, 1.0),
                                        ),
                                    ))
                                },
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(0.))
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(0.5))
                            .bg(colors.border),
                    ),
            );
        // Keep the rows mounted while collapsing so the spring has content to
        // reveal; the clipped container supplies the height transition.
        let content_height: f32 = group
            .annots
            .iter()
            .map(|item| annotation_row_height(window, item, width))
            .sum();
        let mut rows = div().id(("annotation-rows", page)).w_full().overflow_hidden();
        for item in group.annots {
            rows = rows.child(self.render_annotation_row(window, item, width, colors, cx));
        }
        // The spring state is keyed by a per-page id, so a quick second click
        // reverses from the current position instead of restarting the animation.
        let rows = rows.with_spring(
            ("annotation-rows-height", page),
            SpringAnimation::new(ANNOT_GROUP_SPRING).to(if expanded { 1.0_f32 } else { 0.0 }),
            move |rows, progress| {
                let progress = progress.clamp(0.0, 1.0);
                if progress >= 1.0 {
                    // Let the settled section size to its real rows so small
                    // estimation errors never clip the last item.
                    rows.h_auto()
                } else {
                    rows.h(px(content_height * progress))
                }
            },
        );
        column.child(rows).into_any_element()
    }

    fn render_annotation_row(
        &self,
        window: &Window,
        item: AnnotationSnapshot,
        width: f32,
        colors: &NavColors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = (item.page.0 as usize, item.index);
        let selected = self.selected_annotation == Some(key);
        let contents_height = wrapped_height(window, &item.contents, width - 50.0, 12.0);
        let markup_height = wrapped_height(window, &item.markup_text, width - 57.0, 12.0);
        let note_height = if item.contents.is_empty() {
            25.0
        } else {
            12.0 + 32.0 + contents_height
        };
        let content = match item.subtype {
            AnnotationSubtype::Text => render_note_row(&item, contents_height, colors),
            AnnotationSubtype::Ink => {
                render_ink_row(&item, note_height, key, self, colors)
            }
            AnnotationSubtype::Stamp => render_stamp_row(&item, note_height, key, self, colors),
            subtype if is_shape(subtype) => {
                render_shape_row(&item, note_height, key, self, colors)
            }
            _ => render_markup_row(&item, contents_height, markup_height, colors),
        };
        div()
            .id(format!("annotation-row-{}-{}", key.0, key.1))
            .w_full()
            .px(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.selected_annotation = Some(key);
                this.pending_annotation_scroll = true;
                cx.emit(NavigationEvent::SelectAnnotation {
                    page: key.0,
                    index: key.1,
                    preserve_session: event.modifiers().platform,
                    subtype: item.subtype,
                    rect: item.rect,
                });
                cx.emit(NavigationEvent::SelectPage(key.0));
                cx.notify();
            }))
            .child(
                div()
                    .id(format!("annotation-row-bg-{}-{}", key.0, key.1))
                    .w_full()
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(if selected {
                        colors.annot_selected_fill
                    } else {
                        gpui::hsla(0., 0., 0., 0.)
                    })
                    .border_1()
                    .border_color(if selected {
                        colors.annot_selected_border
                    } else {
                        gpui::hsla(0., 0., 0., 0.)
                    })
                    .hover(move |d| d.bg(colors.annot_hover))
                    .child(content),
            )
            .into_any_element()
    }
}

fn is_shape(subtype: AnnotationSubtype) -> bool {
    matches!(
        subtype,
        AnnotationSubtype::Line
            | AnnotationSubtype::Square
            | AnnotationSubtype::Circle
            | AnnotationSubtype::Polygon
            | AnnotationSubtype::PolyLine
    )
}

fn fold_text(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            let cp = c as u32;
            if (0x300..=0x36f).contains(&cp) {
                return None;
            }
            let folded = match c {
                'à'..='å' => 'a',
                'ç' => 'c',
                'è'..='ë' => 'e',
                'ì'..='ï' => 'i',
                'ñ' => 'n',
                'ò'..='ö' => 'o',
                'ù'..='ü' => 'u',
                'ý' | 'ÿ' => 'y',
                '\u{0100}'..='\u{0101}' => 'a',
                '\u{0102}'..='\u{0103}' => 'a',
                '\u{0104}'..='\u{0105}' => 'a',
                '\u{0106}'..='\u{0107}' => 'c',
                '\u{0108}'..='\u{010b}' => 'c',
                '\u{010c}'..='\u{010d}' => 'c',
                '\u{010e}'..='\u{010f}' => 'd',
                '\u{0110}'..='\u{0111}' => 'd',
                '\u{0112}'..='\u{0113}' => 'e',
                '\u{0114}'..='\u{0117}' => 'e',
                '\u{0118}'..='\u{0119}' => 'e',
                '\u{011a}'..='\u{011b}' => 'e',
                '\u{011c}'..='\u{011f}' => 'g',
                '\u{0120}'..='\u{0123}' => 'g',
                '\u{0124}'..='\u{0125}' => 'h',
                '\u{0126}'..='\u{0127}' => 'h',
                '\u{0128}'..='\u{012b}' => 'i',
                '\u{012c}'..='\u{012f}' => 'i',
                '\u{0130}'..='\u{0131}' => 'i',
                '\u{0134}'..='\u{0135}' => 'j',
                '\u{0136}'..='\u{0137}' => 'k',
                '\u{0139}'..='\u{013c}' => 'l',
                '\u{013d}'..='\u{013e}' => 'l',
                '\u{013f}'..='\u{0140}' => 'l',
                '\u{0141}'..='\u{0142}' => 'l',
                '\u{0143}'..='\u{0145}' => 'n',
                '\u{0146}'..='\u{0148}' => 'n',
                '\u{0149}'..='\u{014b}' => 'n',
                '\u{014c}'..='\u{014d}' => 'o',
                '\u{014e}'..='\u{014f}' => 'o',
                '\u{0150}'..='\u{0151}' => 'o',
                '\u{0152}'..='\u{0153}' => 'o',
                '\u{0154}'..='\u{0159}' => 'r',
                '\u{015a}'..='\u{0161}' => 's',
                '\u{0162}'..='\u{0165}' => 't',
                '\u{0166}'..='\u{0167}' => 't',
                '\u{0168}'..='\u{0170}' => 'u',
                '\u{0171}'..='\u{0173}' => 'u',
                '\u{0174}'..='\u{0175}' => 'w',
                '\u{0176}'..='\u{0178}' => 'y',
                '\u{0179}'..='\u{017e}' => 'z',
                _ => c,
            };
            Some(folded)
        })
        .collect()
}

fn wrapped_height(window: &Window, text: &str, width: f32, font_size: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let run = window.text_style().to_run(text.len());
    let lines = window
        .text_system()
        .shape_text(
            text.to_string().into(),
            px(font_size),
            &[run],
            Some(px(width.max(1.0))),
            None,
        )
        .unwrap_or_default();
    // `shape_text` returns one WrappedLine per source line; its visual rows are
    // `wrap_boundaries.len() + 1` (see GPUI's `WrappedLine::size`). Counting only
    // the boundaries made wrapped notes one line too short, so their fixed-height
    // rows overflowed into the next item or section header.
    let visual_lines: usize = lines
        .iter()
        .map(|line| line.wrap_boundaries().len() + 1)
        .sum();
    let line_height = if font_size == 12.0 { 16.0 } else { font_size * 1.4 };
    (visual_lines.max(1) as f32) * line_height
}

fn annotation_row_height(window: &Window, item: &AnnotationSnapshot, width: f32) -> f32 {
    let contents_height = wrapped_height(window, &item.contents, width - 50.0, 12.0);
    let note_height = if item.contents.is_empty() {
        25.0
    } else {
        12.0 + 32.0 + contents_height
    };
    // These constants must match the rendered rows exactly: the inner content
    // height plus the row wrapper's py(3) + border_1() (8px). A 2px per-row
    // shortfall made the collapse animation jump when it switched from the
    // interpolated height to `h_auto()`.
    match item.subtype {
        AnnotationSubtype::Text => 52.0 + contents_height,
        AnnotationSubtype::Ink
        | AnnotationSubtype::Stamp
        | AnnotationSubtype::Line
        | AnnotationSubtype::Square
        | AnnotationSubtype::Circle
        | AnnotationSubtype::Polygon
        | AnnotationSubtype::PolyLine => 151.0 + note_height,
        _ => {
            let markup_height = wrapped_height(window, &item.markup_text, width - 57.0, 12.0);
            51.0 + markup_height + note_height
        }
    }
}

fn formatted_date(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 14 {
        return String::new();
    }
    format!(
        "{}/{}/{}",
        &digits[0..4],
        &digits[4..6],
        &digits[6..8]
    )
}

fn subtype_label(subtype: AnnotationSubtype) -> &'static str {
    match subtype {
        AnnotationSubtype::Text => "Note",
        AnnotationSubtype::FreeText => "Text",
        AnnotationSubtype::Link => "Link",
        AnnotationSubtype::Highlight => "Highlight",
        AnnotationSubtype::Underline => "Underline",
        AnnotationSubtype::Squiggly => "Squiggly",
        AnnotationSubtype::Strikeout => "Strikeout",
        AnnotationSubtype::Stamp => "Stamp",
        AnnotationSubtype::Ink => "Ink",
        AnnotationSubtype::Square => "Square",
        AnnotationSubtype::Circle => "Circle",
        AnnotationSubtype::Line => "Line",
        AnnotationSubtype::Polygon => "Polygon",
        AnnotationSubtype::PolyLine => "Polyline",
        AnnotationSubtype::Caret => "Caret",
        AnnotationSubtype::Popup => "Popup",
        AnnotationSubtype::FileAttachment => "File Attachment",
        AnnotationSubtype::Sound => "Sound",
        _ => "Annotation",
    }
}

fn export_payload(format: ExportFormat, groups: &[AnnotationGroup]) -> String {
    match format {
        ExportFormat::Text => {
            let mut lines = Vec::new();
            for group in groups {
                lines.push(format!("Page {}", group.page + 1));
                for item in &group.annots {
                    lines.push(format!(
                        "[{}] {}  {}",
                        subtype_label(item.subtype),
                        item.title,
                        formatted_date(&item.pdf_date)
                    ));
                    if !item.contents.is_empty() {
                        lines.push(format!("  {}", item.contents));
                    }
                    if !item.markup_text.is_empty() {
                        lines.push(format!("  Quoted: {}", item.markup_text));
                    }
                }
                lines.push(String::new());
            }
            lines.join("\n")
        }
        ExportFormat::Markdown => {
            let mut lines = Vec::new();
            for group in groups {
                lines.push(format!("## Page {}", group.page + 1));
                for item in &group.annots {
                    lines.push(format!(
                        "- **{}** — {} ({})",
                        subtype_label(item.subtype),
                        item.title,
                        formatted_date(&item.pdf_date)
                    ));
                    if !item.contents.is_empty() {
                        lines.push(format!("  {}", item.contents));
                    }
                    if !item.markup_text.is_empty() {
                        lines.push(format!("  > {}", item.markup_text));
                    }
                }
                lines.push(String::new());
            }
            lines.join("\n")
        }
        ExportFormat::Html => {
            let mut body = String::new();
            for group in groups {
                body.push_str(&format!("<h2>Page {}</h2>\n", group.page + 1));
                for item in &group.annots {
                    body.push_str(&format!(
                        "<p><strong>{}</strong> – {} ({})</p>",
                        subtype_label(item.subtype),
                        escape_html(&item.title),
                        escape_html(&formatted_date(&item.pdf_date))
                    ));
                    if !item.contents.is_empty() {
                        body.push_str(&format!("<p>{}</p>", escape_html(&item.contents)));
                    }
                    if !item.markup_text.is_empty() {
                        body.push_str(&format!(
                            "<blockquote>{}</blockquote>",
                            escape_html(&item.markup_text)
                        ));
                    }
                }
            }
            format!(
                "<!DOCTYPE html>\n<html>\n<head><meta charset=\"utf-8\"><title>Annotations</title></head>\n<body>\n{}\n</body>\n</html>",
                body
            )
        }
    }
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn icon_box(data: &'static [u8], colors: &NavColors) -> AnyElement {
    div()
        .w(px(30.))
        .h(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().data(data).size(px(18.)).text_color(colors.text))
        .into_any_element()
}

fn subtype_icon(subtype: AnnotationSubtype) -> &'static [u8] {
    match subtype {
        AnnotationSubtype::Highlight => ICON_HIGHLIGHT,
        AnnotationSubtype::Underline => ICON_UNDERLINE,
        AnnotationSubtype::Squiggly => ICON_SQUIGGLY,
        AnnotationSubtype::Strikeout => ICON_STRIKEOUT,
        _ => ICON_NOTE,
    }
}

fn color_swatch(rgb: (f32, f32, f32), alpha: f32) -> gpui::Rgba {
    gpui::Rgba {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
        a: alpha.clamp(0.0, 1.0),
    }
}

fn header(item: &AnnotationSnapshot, icon: &'static [u8], colors: &NavColors) -> AnyElement {
    div()
        .w_full()
        .h(px(35.))
        .pt(px(5.))
        .flex()
        .items_start()
        .child(
            div()
                .h(px(30.))
                .flex()
                .items_center()
                .child(icon_box(icon, colors))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.text)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .ml_auto()
                        .text_size(px(11.))
                        .text_color(colors.text)
                        .child(formatted_date(&item.pdf_date)),
                ),
        )
        .into_any_element()
}

fn note_badge(
    contents: &str,
    height: f32,
    colors: &NavColors,
    background: Option<gpui::Rgba>,
) -> AnyElement {
    let mut badge = div()
        .w_full()
        .mt(px(12.))
        .mx(px(5.))
        .rounded(px(4.))
        .pb(px(5.))
        .h(px(height));
    if let Some(background) = background {
        badge = badge.bg(background);
    }
    badge
        .child(
            div()
                .h(px(25.))
                .flex()
                .items_center()
                .child(
                    svg()
                        .data(ICON_NOTE)
                        .size(px(16.))
                        .text_color(colors.text),
                )
                .child(
                    div()
                        .ml(px(2.))
                        .text_size(px(11.))
                        .text_color(colors.text)
                        .child("Note"),
                ),
        )
        .child(
            div()
                .px(px(10.))
                .w_full()
                .whitespace_normal()
                .line_height(px(16.))
                .text_size(px(12.))
                .text_color(colors.text)
                .child(contents.to_string()),
        )
        .into_any_element()
}

fn empty_note_space() -> AnyElement {
    div().mt(px(12.)).h(px(13.)).into_any_element()
}

fn render_note_row(item: &AnnotationSnapshot, contents_height: f32, colors: &NavColors) -> AnyElement {
    div()
        .w_full()
        .pb(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .child(icon_box(ICON_NOTE, colors))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.text)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .ml_auto()
                        .text_size(px(11.))
                        .text_color(colors.text)
                        .child(formatted_date(&item.pdf_date)),
                ),
        )
        .child(
            div()
                .mt(px(2.))
                .mx(px(10.))
                .w_full()
                .whitespace_normal()
                .line_height(px(16.))
                .text_size(px(12.))
                .text_color(colors.text)
                .child(item.contents.clone()),
        )
        .h(px(44. + contents_height))
        .into_any_element()
}

fn render_markup_row(
    item: &AnnotationSnapshot,
    contents_height: f32,
    markup_height: f32,
    colors: &NavColors,
) -> AnyElement {
    let mut column = div().w_full();
    column = column.child(
        div()
            .w_full()
            .h(px(35.))
            .pt(px(5.))
            .flex()
            .child(
                div()
                    .w_full()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .child(icon_box(subtype_icon(item.subtype), colors))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.text)
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(11.))
                            .text_color(colors.text)
                            .child(formatted_date(&item.pdf_date)),
                    ),
            ),
    );
    column = column.child(
        div()
            .mt(px(8.))
            .pl(px(14.))
            .pr(px(10.))
            .flex()
            .child(
                div()
                    .w(px(4.))
                    .h(px(markup_height.max(1.)))
                    .bg(color_swatch(item.color, item.alpha)),
            )
            .child(
                div()
                    .ml(px(10.))
                    .flex_1()
                    .min_w(px(0.))
                    .whitespace_normal()
                    .line_height(px(16.))
                    .text_size(px(12.))
                    .text_color(colors.text)
                    .child(item.markup_text.clone()),
            ),
    );
    if item.contents.is_empty() {
        column = column.child(empty_note_space());
    } else {
        column = column.child(note_badge(
            &item.contents,
            32. + contents_height,
            colors,
            Some(color_swatch(item.color, item.alpha)),
        ));
    }
    column.into_any_element()
}

fn render_preview_row(
    icon: &'static [u8],
    preview: AnyElement,
    item: &AnnotationSnapshot,
    note_height: f32,
    colors: &NavColors,
) -> AnyElement {
    let mut column = div().w_full();
    column = column.child(header(item, icon, colors));
    column = column.child(
        div()
            .mt(px(8.))
            .mx(px(5.))
            .h(px(100.))
            .child(preview),
    );
    if item.contents.is_empty() {
        column = column.child(empty_note_space());
    } else {
        column = column.child(note_badge(
            &item.contents,
            (note_height - 12.0).max(1.0),
            colors,
            None,
        ));
    }
    column.into_any_element()
}

fn render_ink_row(
    item: &AnnotationSnapshot,
    note_height: f32,
    key: AnnotationKey,
    panel: &super::NavigationPanelState,
    colors: &NavColors,
) -> AnyElement {
    let icon = if item.alpha < 0.999 {
        ICON_HIGHLIGHTER
    } else {
        ICON_PEN
    };
    let preview = match panel.annotation_previews.get(&key) {
        Some(AnnotationPreview::Vector(geometry)) => {
            vector_thumbnail(geometry.clone(), color_swatch(item.color, item.alpha))
        }
        _ => div().w_full().h_full().into_any_element(),
    };
    render_preview_row(icon, preview, item, note_height, colors)
}

fn render_stamp_row(
    item: &AnnotationSnapshot,
    note_height: f32,
    key: AnnotationKey,
    panel: &super::NavigationPanelState,
    colors: &NavColors,
) -> AnyElement {
    let preview = match panel.annotation_previews.get(&key) {
        Some(AnnotationPreview::Image(image)) => img(ImageSource::Render(image.clone()))
            .w_full()
            .h_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        _ => div().w_full().h_full().into_any_element(),
    };
    render_preview_row(ICON_STAMP, preview, item, note_height, colors)
}

fn render_shape_row(
    item: &AnnotationSnapshot,
    note_height: f32,
    key: AnnotationKey,
    panel: &super::NavigationPanelState,
    colors: &NavColors,
) -> AnyElement {
    let icon = match item.resolved_shape_type.as_str() {
        "circle" => ICON_CIRCLE,
        "line" => ICON_LINE,
        "arrow" => ICON_ARROW,
        _ => ICON_RECTANGLE,
    };
    let preview = match panel.annotation_previews.get(&key) {
        Some(AnnotationPreview::Vector(geometry)) => {
            vector_thumbnail(geometry.clone(), color_swatch(item.color, item.alpha))
        }
        _ => div().w_full().h_full().into_any_element(),
    };
    render_preview_row(icon, preview, item, note_height, colors)
}

#[derive(Clone, Copy)]
struct ThumbTransform {
    scale: f32,
    dx: f32,
    dy: f32,
    origin_x: f32,
    origin_y: f32,
}

fn map_thumb_point(value: Vec2, transform: ThumbTransform) -> Point<Pixels> {
    gpui::point(
        px(transform.origin_x + transform.dx + value.x * transform.scale),
        px(transform.origin_y + transform.dy - value.y * transform.scale),
    )
}

/// Bounding box of the actual ink strokes only. macOS deliberately ignores
/// `/Rect` here: some producers write an oversized rect, which would shrink
/// the thumbnail to invisibility.
fn strokes_bounds(strokes: &[Vec<Vec2>]) -> Option<(f32, f32, f32, f32)> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut has_point = false;
    for stroke in strokes {
        for point in stroke {
            has_point = true;
            min_x = min_x.min(point.x);
            max_x = max_x.max(point.x);
            min_y = min_y.min(point.y);
            max_y = max_y.max(point.y);
        }
    }
    has_point.then_some((min_x, min_y, max_x, max_y))
}

fn transform_for(
    bounds: (f32, f32, f32, f32),
    view_size: (f32, f32),
    pad: f32,
    origin: Point<Pixels>,
    force_scale: Option<f32>,
) -> ThumbTransform {
    let (min_x, min_y, max_x, max_y) = bounds;
    let width = (max_x - min_x).max(0.0);
    let height = (max_y - min_y).max(0.0);
    // Match macOS: fit inside the whole preview view (minus padding), then
    // centre the fitted geometry in that view instead of a square anchored at
    // the cell's leading edge.
    let screen_width = (view_size.0 - pad * 2.0).max(1.0);
    let screen_height = (view_size.1 - pad * 2.0).max(1.0);
    let scale = force_scale.unwrap_or_else(|| {
        if width <= 0.0 && height <= 0.0 {
            1.0
        } else if width <= 0.0 {
            screen_height / height.max(1.0)
        } else if height <= 0.0 {
            screen_width / width.max(1.0)
        } else {
            (screen_width / width).min(screen_height / height)
        }
    });
    ThumbTransform {
        scale,
        dx: (view_size.0 - width * scale) / 2.0 - min_x * scale,
        dy: (view_size.1 - height * scale) / 2.0 + max_y * scale,
        origin_x: origin.x.as_f32(),
        origin_y: origin.y.as_f32(),
    }
}

fn append_path_ops(
    builder: &mut PathBuilder,
    path: &AppearancePath,
    transform: ThumbTransform,
) {
    let mut cursor = 0usize;
    for op in &path.ops {
        match op {
            PathOp::Move | PathOp::Line => {
                if let Some(point) = path.points.get(cursor) {
                    let mapped = map_thumb_point(*point, transform);
                    if *op == PathOp::Move {
                        builder.move_to(mapped);
                    } else {
                        builder.line_to(mapped);
                    }
                    cursor += 1;
                }
            }
            PathOp::Curve => {
                if let (Some(a), Some(b), Some(c)) = (
                    path.points.get(cursor),
                    path.points.get(cursor + 1),
                    path.points.get(cursor + 2),
                ) {
                    builder.cubic_bezier_to(
                        map_thumb_point(*c, transform),
                        map_thumb_point(*a, transform),
                        map_thumb_point(*b, transform),
                    );
                    cursor += 3;
                }
            }
            PathOp::Close => builder.close(),
        }
    }
}

fn vector_thumbnail(
    geometry: Arc<AnnotationVectorSnapshot>,
    fallback: gpui::Rgba,
) -> AnyElement {
    canvas(
        move |_, _, _| (),
        move |bounds, _, window, _| {
            let view_width = bounds.size.width.as_f32();
            let view_height = bounds.size.height.as_f32();
            let view_size = (view_width, view_height);
            let side = view_width.min(view_height);
            let mut paths: Vec<(Path, gpui::Rgba)> = Vec::new();
            match &geometry.geometry {
                arc_pdf_engine::VectorGeometry::Ink {
                    strokes,
                    stroke,
                    line_width,
                } => {
                    let Some(stroke_bounds) = strokes_bounds(strokes) else {
                        log::debug!("[annotation-list] ink preview has no strokes");
                        return;
                    };
                    let raw_width = (stroke_bounds.2 - stroke_bounds.0).max(0.0);
                    let raw_height = (stroke_bounds.3 - stroke_bounds.1).max(0.0);
                    let is_dot = (raw_width <= 0.0 && raw_height <= 0.0)
                        || (raw_width < *line_width && raw_height < *line_width);
                    let transform = transform_for(
                        stroke_bounds,
                        view_size,
                        4.0,
                        bounds.origin,
                        is_dot.then_some(1.0),
                    );
                    let max_line_width = (view_height * 0.25).max(4.0);
                    let effective_width = if is_dot {
                        (*line_width).max(4.0)
                    } else {
                        (*line_width * transform.scale)
                            .max(1.0)
                            .min(max_line_width)
                    };
                    let options = StrokeOptions {
                        line_width: effective_width,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        miter_limit: 4.0,
                    };
                    let mut builder = PathBuilder::stroke(px(options.line_width))
                        .with_style(PathStyle::Stroke(options));
                    for stroke_points in strokes {
                        for (index, point) in stroke_points.iter().enumerate() {
                            let mapped = map_thumb_point(*point, transform);
                            if index == 0 {
                                builder.move_to(mapped);
                            } else {
                                builder.line_to(mapped);
                            }
                        }
                        if stroke_points.len() == 1 {
                            let mapped = map_thumb_point(stroke_points[0], transform);
                            builder.line_to(gpui::point(
                                mapped.x + px(0.02),
                                mapped.y,
                            ));
                        }
                    }
                    if let Ok(path) = builder.build() {
                        let color = stroke.map(|c| rgba(c, fallback.a)).unwrap_or(fallback);
                        log::trace!(
                            "[annotation-list] ink paint strokes={} bbox={:?} scale={:.4} line={:.2} alpha={:.2} origin=({:.1},{:.1})",
                            strokes.len(),
                            stroke_bounds,
                            transform.scale,
                            effective_width,
                            fallback.a,
                            bounds.origin.x.as_f32(),
                            bounds.origin.y.as_f32()
                        );
                        paths.push((path, color));
                    }
                }
                arc_pdf_engine::VectorGeometry::Paths { bbox, paths: source } => {
                    // Shape previews keep the square footprint used by macOS,
                    // but shift that square to the middle of the wider cell.
                    let centered_origin = gpui::point(
                        px(bounds.origin.x.as_f32() + (view_width - side) / 2.0),
                        bounds.origin.y,
                    );
                    let transform = transform_for(
                        (bbox.origin.x, bbox.origin.y, bbox.origin.x + bbox.size.width, bbox.origin.y + bbox.size.height),
                        (side, side),
                        6.0,
                        centered_origin,
                        None,
                    );
                    let fallback_rgb = Rgb {
                        r: fallback.r,
                        g: fallback.g,
                        b: fallback.b,
                    };
                    for path in source {
                        if path.has_fill {
                            let color = path.fill.unwrap_or(fallback_rgb);
                            let mut builder = PathBuilder::fill().with_style(PathStyle::Fill(
                                FillOptions {
                                    fill_rule: if path.fill_type == 2 {
                                        FillRule::EvenOdd
                                    } else {
                                        FillRule::NonZero
                                    },
                                },
                            ));
                            append_path_ops(&mut builder, path, transform);
                            if let Ok(gpui_path) = builder.build() {
                                paths.push((gpui_path, rgba(color, fallback.a)));
                            }
                        }
                        if path.has_stroke {
                            let color = path.stroke.unwrap_or(fallback_rgb);
                            let options = StrokeOptions {
                                line_width: (path.line_width * transform.scale).clamp(1.0, 4.0),
                                line_cap: match path.line_cap {
                                    0 => LineCap::Butt,
                                    1 => LineCap::Round,
                                    _ => LineCap::Square,
                                },
                                line_join: match path.line_join {
                                    0 => LineJoin::Miter,
                                    1 => LineJoin::Round,
                                    _ => LineJoin::Bevel,
                                },
                                miter_limit: path.miter_limit.max(1.0),
                            };
                            let dash = path
                                .dash
                                .iter()
                                .map(|value| px(value * transform.scale))
                                .collect::<Vec<_>>();
                            let mut builder = PathBuilder::stroke(px(options.line_width))
                                .with_style(PathStyle::Stroke(options))
                                .dash_array(&dash);
                            append_path_ops(&mut builder, path, transform);
                            if let Ok(gpui_path) = builder.build() {
                                paths.push((gpui_path, rgba(color, fallback.a)));
                            }
                        }
                    }
                }
                arc_pdf_engine::VectorGeometry::Empty => {}
            }
            // Thumbnails sit on a transparent cell with nothing to show through,
            // so use normal source-over. Multiply blends against the framebuffer's
            // black RGB where there is no background and turns translucent ink grey.
            for (path, color) in paths {
                window.paint_path(path, color);
            }
        },
    )
    .w_full()
    .h_full()
    .into_any_element()
}

fn rgba(color: Rgb, alpha: f32) -> gpui::Rgba {
    gpui::Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: alpha,
    }
}
