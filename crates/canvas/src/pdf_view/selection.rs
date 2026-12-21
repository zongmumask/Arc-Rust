//! Transient text selection: hit testing, drag updates, anchor geometry and
//! markup commit. Selection is UI-only state; only the resulting markup is a
//! reversible document command.

use super::PdfView;
use crate::tool_state::{ToolKind, WorkMode};
use arc_pdf_model::{MarkupStyle, PageId, TextSelection, Vec2};
use gpui::prelude::*;
use gpui::{point, px, size, Bounds, Context, Pixels, Point};

/// Emitted whenever the transient text selection changes. `bounds` is in the
/// reader view's own coordinate space so an anchored panel can be placed
/// without knowing the reader's internal scroll/zoom state.
#[derive(Clone, Debug)]
pub struct SelectionChanged {
    pub selection: Option<TextSelection>,
    pub bounds: Option<Bounds<Pixels>>,
    pub version: u64,
}

/// Emitted once when a selection gesture completes. Text-markup creation must
/// wait for this event: `SelectionChanged` also fires on every drag update,
/// which would otherwise create an annotation mid-gesture and break selection.
#[derive(Clone, Debug)]
pub struct SelectionCommitted {
    pub selection: TextSelection,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PagePoint {
    pub(crate) page: usize,
    pub(crate) x: f32,
    pub(crate) y: f32,
}

/// UI-only state for one text-selection gesture. It is deliberately not a
/// `PdfSession`: selection has no document mutation and must not participate
/// in save/undo. Only the resulting markup becomes a reversible command.
#[derive(Clone, Debug, Default)]
pub(crate) struct SelectionState {
    pub(crate) anchor: Option<PagePoint>,
    pub(crate) head: Option<PagePoint>,
    pub(crate) selection: Option<TextSelection>,
    /// Token for pending actor requests; stale replies are dropped.
    pub(crate) request_id: u64,
    /// Bumped on every published selection change.
    pub(crate) version: u64,
    /// Set once the gesture's final selection has been committed, so a late
    /// actor reply cannot create a second markup.
    pub(crate) committed: bool,
}

// Methods are copied verbatim from the original impl block. The only change
// is that fields are accessed through `super::PdfView`, which Rust permits
// for private fields of a parent module.

impl PdfView {
    pub(crate) fn page_point_from_window(&self, position: Point<Pixels>) -> Option<PagePoint> {
        let bounds = self.scroll_handle.bounds();
        let offset = self.scroll_handle.offset();
        let inset = self.horizontal_inset();
        let doc_x = (position.x.as_f32() - bounds.origin.x.as_f32() - inset - offset.x.as_f32())
            / self.zoom;
        let doc_y =
            (position.y.as_f32() - bounds.origin.y.as_f32() - offset.y.as_f32()) / self.zoom;
        for (index, frame) in self.frames.iter().enumerate() {
            let rect = frame.rect;
            if doc_x >= rect.origin.x
                && doc_x <= rect.origin.x + rect.size.width
                && doc_y >= rect.origin.y
                && doc_y <= rect.origin.y + rect.size.height
            {
                return Some(PagePoint {
                    page: index,
                    x: doc_x - rect.origin.x,
                    y: doc_y - rect.origin.y,
                });
            }
        }
        None
    }

    pub(crate) fn selection_bounds_in_view(
        &self,
        selection: &TextSelection,
    ) -> Option<Bounds<Pixels>> {
        let rect = selection.bounds()?;
        let frame = self.frames.get(selection.page.0 as usize)?;
        let offset = self.scroll_handle.offset();
        let inset = self.horizontal_inset();
        Some(Bounds::new(
            point(
                px(inset + (frame.rect.origin.x + rect.origin.x) * self.zoom + offset.x.as_f32()),
                px((frame.rect.origin.y + rect.origin.y) * self.zoom + offset.y.as_f32()),
            ),
            size(
                px(rect.size.width * self.zoom),
                px(rect.size.height * self.zoom),
            ),
        ))
    }

    fn emit_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.version = self.selection.version.wrapping_add(1);
        let bounds = self
            .selection
            .selection
            .as_ref()
            .and_then(|selection| self.selection_bounds_in_view(selection));
        cx.emit(SelectionChanged {
            selection: self.selection.selection.clone(),
            bounds,
            version: self.selection.version,
        });
        cx.notify();
    }

    fn emit_selection_committed(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selection.committed {
            return false;
        }
        let Some(selection) = self.selection.selection.clone() else {
            return false;
        };
        if selection.is_empty() {
            return false;
        }
        self.selection.committed = true;
        cx.emit(SelectionCommitted { selection });
        true
    }

    /// Async text hit test for the hover cursor. Throttled to cell-sized moves
    /// so dragging or idle jitter does not flood the pdfium actor.
    pub(crate) fn update_hover_cursor(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pages_view_active {
            if self.hover_text {
                self.hover_text = false;
                cx.notify();
            }
            if self.read_hover.take().is_some() || self.link_hover {
                self.link_hover = false;
                cx.notify();
            }
            return;
        }
        let Some(point) = self.page_point_from_window(at) else {
            self.last_hover_point = None;
            if self.hover_text {
                self.hover_text = false;
                cx.notify();
            }
            if self.read_hover.take().is_some() || self.link_hover {
                self.link_hover = false;
                cx.notify();
            }
            return;
        };
        let cell = (
            point.page,
            (point.x / 4.0).floor() as i32,
            (point.y / 4.0).floor() as i32,
        );
        if self.last_hover_point.is_some_and(|last| last == cell) {
            return;
        }
        self.last_hover_point = Some(cell);

        // Read mode: hit-test annotations synchronously from the cached
        // snapshots so both the cursor and the dashed outline react on the
        // first move (mirrors `ReadToolController.handleMouseMoved`).
        // In Edit mode the selection tool uses the editable-element hover
        // overlay instead of the read-mode annotation hover; do not paint both.
        let in_read_mode =
            self.tool_state.tool() == ToolKind::Read && self.tool_state.mode() != WorkMode::Edit;
        if in_read_mode {
            let page_id = PageId(point.page as u32);
            let position = Vec2::new(point.x, point.y);
            // Links win over annotations (Swift `elementAt` checks web links
            // first) and never show a dashed outline, matching macOS.
            let over_link = self.link_at(page_id, position).is_some();
            let hover = if over_link {
                None
            } else {
                self.read_annotation_at(page_id, position)
            };
            if self.link_hover != over_link || self.read_hover != hover {
                self.link_hover = over_link;
                self.read_hover = hover;
                cx.notify();
            }
        } else if self.read_hover.take().is_some() || self.link_hover {
            self.link_hover = false;
            cx.notify();
        }

        let token = self.hover_token.wrapping_add(1);
        self.hover_token = token;
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        let page = PageId(point.page as u32);
        let position = Vec2::new(point.x, point.y);
        cx.spawn(async move |_, cx| {
            let hit = actor
                .hit_test_text(page, position)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .is_some();
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    if view.hover_token == token && view.hover_text != hit {
                        view.hover_text = hit;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn refresh_selection_bounds(&mut self, cx: &mut Context<Self>) {
        if self.selection.selection.is_some() {
            self.emit_selection(cx);
        }
    }

    fn request_selection_at(&mut self, at: PagePoint, word: bool, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        let page = PageId(at.page as u32);
        let point = Vec2::new(at.x, at.y);
        let token = self.selection.request_id.wrapping_add(1);
        self.selection.request_id = token;
        cx.spawn(async move |_, cx| {
            let Some(index) = actor
                .hit_test_text(page, point)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
            else {
                return;
            };
            let result = actor.select_text(page, index, index, token, word).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    if view.selection.request_id != token {
                        return;
                    }
                    if let Ok(Ok(Some(selection))) = result {
                        view.selection.selection = Some(selection);
                        view.emit_selection(cx);
                        if view.selection.anchor.is_none() {
                            view.emit_selection_committed(cx);
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn request_drag_selection(
        &mut self,
        anchor: PagePoint,
        head: PagePoint,
        cx: &mut Context<Self>,
    ) {
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        let anchor_page = PageId(anchor.page as u32);
        let head_page = PageId(head.page as u32);
        let token = self.selection.request_id.wrapping_add(1);
        self.selection.request_id = token;
        cx.spawn(async move |_, cx| {
            let a = actor
                .hit_test_text(anchor_page, Vec2::new(anchor.x, anchor.y))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            let b = actor
                .hit_test_text(head_page, Vec2::new(head.x, head.y))
                .await
                .ok()
                .and_then(Result::ok)
                .flatten();
            let Some((start, end)) = a.zip(b) else { return };
            let result = actor.select_text(head_page, start, end, token, false).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    if view.selection.request_id != token {
                        return;
                    }
                    if let Ok(Ok(Some(selection))) = result {
                        view.selection.selection = Some(selection);
                        view.emit_selection(cx);
                        if view.selection.anchor.is_none() {
                            view.emit_selection_committed(cx);
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn finish_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.anchor = None;
        self.selection.head = None;
        self.emit_selection_committed(cx);
        self.emit_selection(cx);
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection = SelectionState {
            request_id: self.selection.request_id.wrapping_add(1),
            ..Default::default()
        };
        self.emit_selection(cx);
    }

    pub fn set_mark_style(
        &mut self,
        subtype: arc_pdf_model::MarkupSubtype,
        cx: &mut Context<Self>,
    ) {
        self.mark_style.subtype = subtype;
        cx.notify();
    }

    pub fn create_markup(
        &mut self,
        selection: &TextSelection,
        style: MarkupStyle,
        cx: &mut Context<Self>,
    ) {
        if selection.is_empty() {
            return;
        }
        let edit = arc_pdf_worker::MarkupEdit {
            page: selection.page,
            style,
            quads: selection.rects.clone(),
        };
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _created = actor.create_markup(edit).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    // Markup is an annotation-channel change: only refresh the
                    // annotation layer, never the page content generation.
                    view.load_annotations(cx);
                    view.clear_selection(cx);
                });
            }
        })
        .detach();
    }

    // Mouse handlers call into these helpers from pdf_view.rs.
    pub(crate) fn handle_selection_mouse_down(
        &mut self,
        at: gpui::Point<Pixels>,
        click_count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(point) = self.page_point_from_window(at) else {
            self.clear_selection(cx);
            return;
        };
        self.selection.anchor = Some(point);
        self.selection.head = Some(point);
        self.selection.selection = None;
        self.selection.committed = false;
        self.request_selection_at(point, click_count >= 2, cx);
    }

    pub(crate) fn handle_selection_mouse_move(
        &mut self,
        at: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.selection.anchor else {
            return;
        };
        let Some(point) = self.page_point_from_window(at) else {
            return;
        };
        let head = self.selection.head.unwrap_or(point);
        if (point.x - head.x).abs() < 5.0 && (point.y - head.y).abs() < 5.0 {
            return;
        }
        self.selection.head = Some(point);
        self.request_drag_selection(anchor, point, cx);
    }

    pub(crate) fn handle_selection_mouse_up(&mut self, cx: &mut Context<Self>) {
        self.finish_selection(cx);
    }
}
