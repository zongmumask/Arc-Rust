//! Shared Edit-mode interaction state: hovered editable element, dashed
//! outline and alignment snapping.
//!
//! Mirrors Swift `EditableElementDetector` + `AlignmentGuideSystem`. Text
//! hit testing stays behind the actor; annotation/link rectangles come from
//! the view's snapshot cache.

use super::PdfView;
use crate::tool_state::{ToolKind, WorkMode};
use arc_pdf_engine::{element_at, PageElement, PageElementKind, ParagraphSnapshot};
use arc_pdf_model::{PageId, Rect, Vec2};
use gpui::{point, px, AppContext, Context, PathBuilder, Pixels, Point};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditHoverKind {
    Text,
    Image,
    Vector,
    Link,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditHover {
    pub page: PageId,
    pub rect: Rect,
    pub kind: EditHoverKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextEditFrame {
    pub page: PageId,
    pub rect: Rect,
    pub char_rects: Vec<Rect>,
    /// Global (page-wide reading-order) caret index, as stored by `PdfWindow`
    /// for text replacement. `char_rects` is paragraph-local, so drawing
    /// subtracts `char_start` to obtain the local index.
    pub caret: usize,
    /// Global start index of the paragraph inside the page text model.
    pub char_start: usize,
    pub caret_visible: bool,
}

const EDIT_CONTENT_INSET_PT: f32 = 6.0;
const EDIT_CONTROL_MARGIN_PT: f32 = 2.0;
/// Padding from the content rect to the dashed border. Both the hover outline
/// and the selected edit box use this, matching macOS `Constants.editViewMargin`.
const EDIT_CONTENT_PADDING_PT: f32 = EDIT_CONTENT_INSET_PT - EDIT_CONTROL_MARGIN_PT;
const EDIT_CORNER_RADIUS_PT: f32 = 3.0;

impl PdfView {
    /// Load the per-page editable-element cache exactly like Swift's
    /// `PageView.editableElementDetector()`: once per page, asynchronous, with
    /// no blocking on the first hover or click.
    pub(crate) fn ensure_page_elements(&mut self, page: PageId, cx: &mut Context<Self>) {
        if self.edit_elements.contains_key(&page) || self.edit_elements_pending.contains(&page) {
            return;
        }
        self.edit_elements_pending.insert(page);
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = actor.extract_elements(page).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    view.edit_elements_pending.remove(&page);
                    if let Ok(Ok(elements)) = result {
                        view.edit_elements.insert(page, elements);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Synchronous hit test against the cached elements. Mirrors Swift
    /// `EditableHoverController.hitTest`: link first, paragraph/image next,
    /// front-most vector last.
    pub(crate) fn edit_element_at(&self, page: PageId, point: Vec2) -> Option<PageElement> {
        let elements = self.edit_elements.get(&page)?;
        element_at(elements, point)
    }

    /// Swift `EditableHoverController.filterElement`: each creation mode
    /// highlights only its own element type; the selection tool sees all.
    fn filtered_hover_element(&self, element: PageElement, tool: ToolKind) -> Option<PageElement> {
        let matches = match tool {
            ToolKind::Read => true,
            ToolKind::Text => matches!(element.kind, PageElementKind::Paragraph(_)),
            ToolKind::Image => matches!(element.kind, PageElementKind::Image { .. }),
            ToolKind::Link => matches!(element.kind, PageElementKind::Link { .. }),
            _ => false,
        };
        matches.then_some(element)
    }

    pub(crate) fn update_edit_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let tool = self.tool_state.tool();
        if self.tool_state.mode() != WorkMode::Edit
            || !matches!(
                tool,
                ToolKind::Read | ToolKind::Text | ToolKind::Image | ToolKind::Link
            )
        {
            self.clear_edit_hover(cx);
            return;
        }
        let Some(point) = self.page_point_from_window(at) else {
            self.clear_edit_hover(cx);
            return;
        };
        let page = PageId(point.page as u32);
        let position = Vec2::new(point.x, point.y);
        self.ensure_page_elements(page, cx);
        let Some(element) = self
            .edit_element_at(page, position)
            .and_then(|element| self.filtered_hover_element(element, tool))
        else {
            self.clear_edit_hover(cx);
            return;
        };
        let kind = match element.kind {
            PageElementKind::Paragraph(_) => EditHoverKind::Text,
            PageElementKind::Image { .. } => EditHoverKind::Image,
            PageElementKind::Vector { .. } => EditHoverKind::Vector,
            PageElementKind::Link { .. } => EditHoverKind::Link,
        };
        let hover = EditHover {
            page: element.page,
            rect: element.rect,
            kind,
        };
        if self.edit_hover.as_ref() != Some(&hover) {
            self.edit_hover = Some(hover);
            cx.notify();
        }
    }

    fn clear_edit_hover(&mut self, cx: &mut Context<Self>) {
        if self.edit_hover.take().is_some() {
            cx.notify();
        }
    }

    /// Install the view-side text editor for the clicked paragraph. This is
    /// the Rust counterpart of Swift `TextEditSession`: the session owns the
    /// paragraph bounds, character boxes and caret chrome.
    pub fn begin_text_edit_frame(
        &mut self,
        paragraph: &ParagraphSnapshot,
        caret: usize,
        cx: &mut Context<Self>,
    ) {
        let token = self.edit_caret_blink_token.wrapping_add(1);
        self.edit_caret_blink_token = token;
        self.edit_frame = Some(TextEditFrame {
            page: paragraph.page,
            rect: paragraph.rect,
            char_rects: paragraph.char_rects.clone(),
            caret,
            char_start: paragraph.start,
            caret_visible: true,
        });
        self.clear_edit_hover(cx);
        cx.notify();

        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let Some(this) = this.upgrade() else {
                break;
            };
            cx.update_entity(&this, |view: &mut Self, cx| {
                if view.edit_caret_blink_token != token || view.edit_frame.is_none() {
                    return;
                }
                if let Some(frame) = view.edit_frame.as_mut() {
                    frame.caret_visible = !frame.caret_visible;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn update_text_edit_caret(&mut self, caret: usize, cx: &mut Context<Self>) {
        let Some(frame) = self.edit_frame.as_mut() else {
            return;
        };
        frame.caret = caret;
        frame.caret_visible = true;
        cx.notify();
    }

    pub fn clear_text_edit_frame(&mut self, cx: &mut Context<Self>) {
        self.edit_caret_blink_token = self.edit_caret_blink_token.wrapping_add(1);
        if self.edit_frame.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn rounded_rect(
        builder: &mut PathBuilder,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
    ) {
        let radius = radius.min((right - left) * 0.5).min((bottom - top) * 0.5);
        builder.move_to(point(px(left + radius), px(top)));
        builder.line_to(point(px(right - radius), px(top)));
        builder.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            false,
            true,
            point(px(right), px(top + radius)),
        );
        builder.line_to(point(px(right), px(bottom - radius)));
        builder.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            false,
            true,
            point(px(right - radius), px(bottom)),
        );
        builder.line_to(point(px(left + radius), px(bottom)));
        builder.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            false,
            true,
            point(px(left), px(bottom - radius)),
        );
        builder.line_to(point(px(left), px(top + radius)));
        builder.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            false,
            true,
            point(px(left + radius), px(top)),
        );
        builder.close();
    }

    fn circle(builder: &mut PathBuilder, center_x: f32, center_y: f32, radius: f32) {
        let k = radius * 0.552_284_8;
        builder.move_to(point(px(center_x + radius), px(center_y)));
        builder.cubic_bezier_to(
            point(px(center_x), px(center_y + radius)),
            point(px(center_x + radius), px(center_y + k)),
            point(px(center_x + k), px(center_y + radius)),
        );
        builder.cubic_bezier_to(
            point(px(center_x - radius), px(center_y)),
            point(px(center_x - k), px(center_y + radius)),
            point(px(center_x - radius), px(center_y + k)),
        );
        builder.cubic_bezier_to(
            point(px(center_x), px(center_y - radius)),
            point(px(center_x - radius), px(center_y - k)),
            point(px(center_x - k), px(center_y - radius)),
        );
        builder.cubic_bezier_to(
            point(px(center_x + radius), px(center_y)),
            point(px(center_x + k), px(center_y - radius)),
            point(px(center_x + radius), px(center_y - k)),
        );
        builder.close();
    }

    /// Dashed edit frame, left/right control points and blinking caret, all
    /// in the same view coordinate space as draft annotation paths.
    pub(crate) fn text_edit_paint_paths(&self) -> Vec<crate::annotation_layer::VectorPaintPath> {
        use gpui::Rgba;
        let Some(edit) = self.edit_frame.as_ref() else {
            return Vec::new();
        };
        let Some(frame) = self.frames.get(edit.page.0 as usize) else {
            return Vec::new();
        };
        let zoom = self.zoom;
        let scroll_origin = self.scroll_handle.bounds().origin;
        let inset = self.horizontal_inset() + scroll_origin.x.as_f32();
        let top = scroll_origin.y.as_f32();
        let map_x = frame.rect.origin.x * zoom + inset;
        let map_y = frame.rect.origin.y * zoom + top;
        let content_left = edit.rect.origin.x * zoom + map_x;
        let content_top = edit.rect.origin.y * zoom + map_y;
        let content_right = content_left + edit.rect.size.width * zoom;
        let content_bottom = content_top + edit.rect.size.height * zoom;
        let outer_left = content_left - EDIT_CONTENT_INSET_PT * zoom;
        let outer_top = content_top - EDIT_CONTENT_INSET_PT * zoom;
        let outer_right = content_right + EDIT_CONTENT_INSET_PT * zoom;
        let outer_bottom = content_bottom + EDIT_CONTENT_INSET_PT * zoom;
        let border_left = outer_left + EDIT_CONTROL_MARGIN_PT * zoom;
        let border_top = outer_top + EDIT_CONTROL_MARGIN_PT * zoom;
        let border_right = outer_right - EDIT_CONTROL_MARGIN_PT * zoom;
        let border_bottom = outer_bottom - EDIT_CONTROL_MARGIN_PT * zoom;
        let blue = Rgba {
            r: 0.0,
            g: 0.478,
            b: 1.0,
            a: 1.0,
        };
        let mut out = Vec::new();

        let mut border = PathBuilder::stroke(px(0.6)).dash_array(&[px(4.), px(2.)]);
        Self::rounded_rect(
            &mut border,
            border_left,
            border_top,
            border_right,
            border_bottom,
            EDIT_CORNER_RADIUS_PT * zoom,
        );
        if let Ok(path) = border.build() {
            out.push(crate::annotation_layer::VectorPaintPath { path, color: blue });
        }

        let radius = EDIT_CONTROL_MARGIN_PT * zoom;
        let middle_y = (border_top + border_bottom) * 0.5;
        for center_x in [border_left, border_right] {
            let mut fill = PathBuilder::fill();
            Self::circle(&mut fill, center_x, middle_y, radius);
            if let Ok(path) = fill.build() {
                out.push(crate::annotation_layer::VectorPaintPath {
                    path,
                    color: Rgba {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                });
            }
            let mut stroke = PathBuilder::stroke(px(1.0));
            Self::circle(&mut stroke, center_x, middle_y, radius);
            if let Ok(path) = stroke.build() {
                out.push(crate::annotation_layer::VectorPaintPath { path, color: blue });
            }
        }

        if edit.caret_visible {
            // `char_rects` is paragraph-local; `caret` is the global index kept
            // by `PdfWindow`. Subtract the paragraph start before indexing.
            let local_caret = edit.caret.saturating_sub(edit.char_start);
            let caret_char = edit.char_rects.get(local_caret).copied();
            let (caret_x, caret_top, caret_height) = match caret_char {
                Some(rect) => (
                    rect.origin.x * zoom + map_x,
                    rect.origin.y * zoom + map_y,
                    rect.size.height * zoom,
                ),
                // End of paragraph: anchor to the right edge of the last glyph,
                // matching Swift `getCursorRect`'s trailing-caret behaviour.
                None => match edit.char_rects.last() {
                    Some(last) => (
                        (last.origin.x + last.size.width) * zoom + map_x,
                        last.origin.y * zoom + map_y,
                        last.size.height * zoom,
                    ),
                    None => (content_right, content_top, edit.rect.size.height * zoom),
                },
            };
            let mut caret = PathBuilder::fill();
            caret.move_to(point(px(caret_x), px(caret_top)));
            caret.line_to(point(px(caret_x + 1.0), px(caret_top)));
            caret.line_to(point(px(caret_x + 1.0), px(caret_top + caret_height)));
            caret.line_to(point(px(caret_x), px(caret_top + caret_height)));
            caret.close();
            if let Ok(path) = caret.build() {
                out.push(crate::annotation_layer::VectorPaintPath { path, color: blue });
            }
        }
        out
    }

    /// Caret rectangle in window coordinates (top-left origin, px). Reuses the
    /// same mapping as the painted caret so IME candidate placement and the
    /// marked-text capsule land exactly on the glyph being edited.
    pub fn text_caret_window_rect(&self) -> Option<Rect> {
        let edit = self.edit_frame.as_ref()?;
        let frame = self.frames.get(edit.page.0 as usize)?;
        let zoom = self.zoom;
        let scroll_origin = self.scroll_handle.bounds().origin;
        let inset = self.horizontal_inset() + scroll_origin.x.as_f32();
        let top = scroll_origin.y.as_f32();
        let map_x = frame.rect.origin.x * zoom + inset;
        let map_y = frame.rect.origin.y * zoom + top;
        // `char_rects` is paragraph-local; `caret` is the global page index.
        let local_caret = edit.caret.saturating_sub(edit.char_start);
        let (x, y, height) = match edit.char_rects.get(local_caret).copied() {
            Some(rect) => (
                rect.origin.x * zoom + map_x,
                rect.origin.y * zoom + map_y,
                rect.size.height * zoom,
            ),
            // End of paragraph: trailing edge of the final glyph, matching the
            // painted caret and Swift `getCursorRect`.
            None => match edit.char_rects.last() {
                Some(last) => (
                    (last.origin.x + last.size.width) * zoom + map_x,
                    last.origin.y * zoom + map_y,
                    last.size.height * zoom,
                ),
                None => (
                    (edit.rect.origin.x + edit.rect.size.width) * zoom + map_x,
                    edit.rect.origin.y * zoom + map_y,
                    edit.rect.size.height * zoom,
                ),
            },
        };
        Some(Rect::new(x, y, 1.0, height.max(1.0)))
    }

    /// Align a dragged rectangle to the page centre and 12pt side guides,
    /// matching Swift's 5pt threshold / 8pt snap behaviour in a compact form.
    pub fn snap_edit_rect(&self, page: usize, rect: Rect) -> Rect {
        let Some(size) = self.page_sizes.get(page) else {
            return rect;
        };
        let mut x = rect.origin.x;
        let mut y = rect.origin.y;
        let guides = [size.width * 0.5, 12.0, size.width - 12.0 - rect.size.width];
        for guide in guides {
            if (x - guide).abs() <= 5.0 {
                x = guide;
            }
        }
        if (y - 12.0).abs() <= 5.0 {
            y = 12.0;
        }
        if (y + rect.size.height + 12.0 - size.height).abs() <= 5.0 {
            y = size.height - rect.size.height - 12.0;
        }
        Rect::new(x, y, rect.size.width, rect.size.height)
    }

    /// Vector path for one dashed Edit outline, in the same coordinate space
    /// as draft annotation paths.
    fn edit_outline_path(
        &self,
        hover: &EditHover,
        alpha: f32,
    ) -> Option<crate::annotation_layer::VectorPaintPath> {
        use gpui::{PathBuilder, Rgba};
        let frame = self.frames.get(hover.page.0 as usize)?;
        let zoom = self.zoom;
        let scroll_origin = self.scroll_handle.bounds().origin;
        let inset = self.horizontal_inset() + scroll_origin.x.as_f32();
        let top = scroll_origin.y.as_f32();
        let mut builder = PathBuilder::stroke(px(0.4)).dash_array(&[px(4.), px(2.)]);
        // Match the selected edit box's dashed border: its frame is the content
        // rect padded by EDIT_CONTENT_INSET_PT and trimmed by the control-point
        // margin, so the visible border sits EDIT_CONTENT_PADDING_PT outside the
        // content.
        let padding = EDIT_CONTENT_PADDING_PT * zoom;
        let left = (frame.rect.origin.x + hover.rect.origin.x) * zoom + inset - padding;
        let top_y = (frame.rect.origin.y + hover.rect.origin.y) * zoom + top - padding;
        let right = left + hover.rect.size.width * zoom + padding * 2.0;
        let bottom = top_y + hover.rect.size.height * zoom + padding * 2.0;
        Self::rounded_rect(
            &mut builder,
            left,
            top_y,
            right,
            bottom,
            EDIT_CORNER_RADIUS_PT * zoom,
        );
        let path = builder.build().ok()?;
        Some(crate::annotation_layer::VectorPaintPath {
            path,
            color: Rgba {
                r: 0.0,
                g: 0.478,
                b: 1.0,
                a: alpha,
            },
        })
    }

    pub(crate) fn edit_hover_path(&self) -> Option<crate::annotation_layer::VectorPaintPath> {
        self.edit_hover
            .as_ref()
            .and_then(|hover| self.edit_outline_path(hover, 0.5))
    }

    pub(crate) fn edit_selection_path(&self) -> Option<crate::annotation_layer::VectorPaintPath> {
        self.edit_selection
            .as_ref()
            .and_then(|hover| self.edit_outline_path(hover, 0.85))
    }
}
