//! Mouse-driven drawing tools for the Markup work mode.
//!
//! Mirrors Swift's stateless `ToolController` + `PageView.activeSession`
//! split: the gesture lives here as `DrawingDraft`, and the committed result
//! is a send-safe `AnnotationEdit` replayed by the actor's undo commands.

use super::PdfView;
use crate::annotation_layer::VectorPaintPath;
use crate::tool_state::ToolKind;
use arc_pdf_core::{AnnotationEdit, AnnotationKind, PageId, Rect, Vec2};
use arc_pdf_engine::AnnotationSubtype;
use gpui::{AppContext, Context, EventEmitter, PathBuilder, Point, Pixels, Rgba, Window, point, px};
use std::collections::HashSet;

/// Emitted after any drawing annotation is created or erased so the window
/// can refresh Undo/Redo menu status.
pub struct AnnotationEdited;

impl EventEmitter<AnnotationEdited> for PdfView {}

#[derive(Clone, Debug)]
pub(crate) enum DrawingDraft {
    None,
    Pan {
        start: Point<Pixels>,
        offset: Point<Pixels>,
    },
    Ink {
        page: usize,
        points: Vec<Vec2>,
    },
    Shape {
        page: usize,
        start: Vec2,
        end: Vec2,
    },
    Eraser {
        erased: HashSet<(u32, usize)>,
    },
}

impl Default for DrawingDraft {
    fn default() -> Self {
        Self::None
    }
}

impl PdfView {
    /// Style for pen/highlighter/shape tools, matching the Swift property
    /// popovers' defaults and user-selected values.
    pub fn set_draw_style(
        &mut self,
        color: (f32, f32, f32),
        opacity: f32,
        line_width: f32,
        cx: &mut Context<Self>,
    ) {
        self.draw_color = color;
        self.draw_opacity = opacity;
        self.draw_line_width = line_width;
        cx.notify();
    }

    pub fn set_stamp_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.stamp_text = text;
        cx.notify();
    }

    fn is_drawing_tool(&self) -> bool {
        matches!(
            self.tool_state.tool(),
            ToolKind::Hand
                | ToolKind::InkPen
                | ToolKind::InkHighlighter
                | ToolKind::Rectangle
                | ToolKind::Circle
                | ToolKind::Line
                | ToolKind::Arrow
                | ToolKind::StickyNote
                | ToolKind::Eraser
                | ToolKind::Stamp
        )
    }

    fn point_on_page(&self, position: Point<Pixels>) -> Option<(usize, Vec2)> {
        let point = self.page_point_from_window(position)?;
        Some((point.page, Vec2::new(point.x, point.y)))
    }

    /// Returns true when the gesture was consumed by a drawing tool.
    pub(crate) fn handle_drawing_mouse_down(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_drawing_tool() {
            return false;
        }
        match self.tool_state.tool() {
            ToolKind::Hand => {
                self.drawing = DrawingDraft::Pan {
                    start: position,
                    offset: self.scroll_handle.offset(),
                };
                true
            }
            ToolKind::StickyNote | ToolKind::Stamp => {
                if let Some((page, point)) = self.point_on_page(position) {
                    let size = if self.tool_state.tool() == ToolKind::Stamp {
                        48.0
                    } else {
                        20.0
                    };
                    let edit = AnnotationEdit {
                        page: PageId(page as u32),
                        kind: if self.tool_state.tool() == ToolKind::Stamp {
                            AnnotationKind::Stamp
                        } else {
                            AnnotationKind::TextNote
                        },
                        rect: Rect::new(
                            point.x - size / 2.0,
                            point.y - size / 2.0,
                            size,
                            size,
                        ),
                        points: Vec::new(),
                        color: if self.tool_state.tool() == ToolKind::Stamp {
                            self.draw_color
                        } else {
                            (1.0, 1.0, 0.0)
                        },
                        opacity: 1.0,
                        line_width: 1.0,
                        contents: if self.tool_state.tool() == ToolKind::Stamp {
                            self.stamp_text.clone()
                        } else {
                            String::new()
                        },
                    };
                    if self.tool_state.tool() == ToolKind::StickyNote {
                        self.commit_text_note_annotation(edit, cx);
                    } else {
                        self.commit_annotation(edit, cx);
                    }
                }
                true
            }
            ToolKind::InkPen | ToolKind::InkHighlighter => {
                if let Some((page, point)) = self.point_on_page(position) {
                    self.drawing = DrawingDraft::Ink {
                        page,
                        points: vec![point],
                    };
                }
                true
            }
            ToolKind::Rectangle
            | ToolKind::Circle
            | ToolKind::Line
            | ToolKind::Arrow => {
                if let Some((page, point)) = self.point_on_page(position) {
                    self.drawing = DrawingDraft::Shape {
                        page,
                        start: point,
                        end: point,
                    };
                }
                true
            }
            ToolKind::Eraser => {
                self.drawing = DrawingDraft::Eraser {
                    erased: HashSet::new(),
                };
                self.erase_at(position, cx);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn handle_drawing_mouse_move(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_drawing_tool() {
            return false;
        }
        if matches!(self.drawing, DrawingDraft::Eraser { .. }) {
            self.erase_at(position, cx);
            return true;
        }
        let page_point = self.point_on_page(position);
        match &mut self.drawing {
            DrawingDraft::Pan { start, offset } => {
                let delta = gpui::point(position.x - start.x, position.y - start.y);
                self.scroll_handle.set_offset(gpui::point(
                    offset.x - delta.x,
                    offset.y - delta.y,
                ));
                cx.notify();
                true
            }
            DrawingDraft::Ink { page, points } => {
                if let Some((point_page, point)) = page_point {
                    if point_page == *page
                        && points.last().map_or(true, |last| {
                            (last.x - point.x).abs() + (last.y - point.y).abs() > 1.0
                        })
                    {
                        points.push(point);
                        cx.notify();
                    }
                }
                true
            }
            DrawingDraft::Shape { page, end, .. } => {
                if let Some((point_page, point)) = page_point {
                    if point_page == *page {
                        *end = point;
                        cx.notify();
                    }
                }
                true
            }
            DrawingDraft::Eraser { .. } | DrawingDraft::None => false,
        }
    }

    pub(crate) fn handle_drawing_mouse_up(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_drawing_tool() {
            return false;
        }
        let draft = std::mem::take(&mut self.drawing);
        let tool = self.tool_state.tool();
        match draft {
            DrawingDraft::Ink { page, points } if points.len() >= 2 => {
                let highlighter = tool == ToolKind::InkHighlighter;
                let edit = AnnotationEdit::ink(
                    PageId(page as u32),
                    points,
                    self.draw_color,
                    if highlighter { self.draw_opacity } else { 1.0 },
                    self.draw_line_width,
                    highlighter,
                );
                // macOS keeps finished strokes as a temporary DrawingShapeLayer
                // until a commit boundary (tool switch, save, exit).
                self.draft_edits.push(edit);
            }
            DrawingDraft::Shape { page, start, end } => {
                let kind = match tool {
                    ToolKind::Rectangle => AnnotationKind::Rectangle,
                    ToolKind::Circle => AnnotationKind::Circle,
                    ToolKind::Line => AnnotationKind::Line,
                    ToolKind::Arrow => AnnotationKind::Arrow,
                    _ => AnnotationKind::Rectangle,
                };
                let normalized = if (end.x - start.x).abs() < 1.0 && (end.y - start.y).abs() < 1.0 {
                    Vec2::new(start.x + 100.0, start.y + 100.0)
                } else {
                    end
                };
                let edit = AnnotationEdit::shape(
                    PageId(page as u32),
                    kind,
                    start,
                    normalized,
                    self.draw_color,
                    self.draw_line_width,
                );
                self.commit_annotation(edit, cx);
            }
            _ => {}
        }
        cx.notify();
        true
    }

    fn commit_annotation(&self, edit: AnnotationEdit, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.create_annotation(edit).await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    view.load_annotations(cx);
                    cx.emit(AnnotationEdited);
                });
            }
        })
        .detach();
    }

    /// Sticky Note equivalent of Swift `StickyNoteTool.createStickyNote`'s
    /// `onCreated`: after the annotation exists, select it and emit the panel
    /// request so `PdfWindow` opens the anchored note editor immediately.
    fn commit_text_note_annotation(&self, edit: AnnotationEdit, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let page = edit.page.0 as usize;
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let created = actor.create_annotation(edit).await;
            let snapshots = actor.annotations().await.ok().and_then(|result| result.ok());
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    if let Some(items) = snapshots {
                        view.annotation_snapshots = items;
                        view.request_visible_annotation_layers(cx);
                    }
                    if let Ok(Ok(Some(index))) = created {
                        if let Some(snapshot) = view
                            .annotation_snapshots
                            .iter()
                            .find(|item| item.page.0 as usize == page && item.index == index)
                            .cloned()
                        {
                            view.select_annotation(page, index, true, cx);
                            view.emit_annotation_panel(Some(snapshot), cx);
                        }
                    }
                    view.load_annotations(cx);
                    cx.emit(AnnotationEdited);
                });
            }
        })
        .detach();
    }

    /// Commit boundary: mirror Swift `commitAllActiveSessions`. All retained
    /// draft strokes are written to PDF in one batch and then removed from
    /// the draft layer.
    pub fn commit_pending_annotations(&mut self, cx: &mut Context<Self>) {
        if self.draft_edits.is_empty() {
            return;
        }
        for edit in std::mem::take(&mut self.draft_edits) {
            self.commit_annotation(edit, cx);
        }
        cx.notify();
    }

    fn erase_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((page, point)) = self.point_on_page(position) else {
            return;
        };
        let DrawingDraft::Eraser { erased } = &mut self.drawing else {
            return;
        };
        let page_height = self
            .page_sizes
            .get(page)
            .map(|size| size.height)
            .unwrap_or_default();
        let candidates: Vec<(u32, usize)> = self
            .annotation_snapshots
            .iter()
            .filter(|snapshot| {
                snapshot.page.0 as usize == page
                    && matches!(
                        snapshot.subtype,
                        AnnotationSubtype::Text
                            | AnnotationSubtype::Line
                            | AnnotationSubtype::Square
                            | AnnotationSubtype::Circle
                            | AnnotationSubtype::Ink
                            | AnnotationSubtype::Stamp
                    )
            })
            .filter(|snapshot| {
                let rect = snapshot.rect;
                let view_rect = Rect::new(
                    rect.origin.x,
                    page_height - (rect.origin.y + rect.size.height),
                    rect.size.width,
                    rect.size.height,
                );
                rect_contains(view_rect, point)
            })
            .map(|snapshot| (snapshot.page.0, snapshot.index))
            .filter(|key| !erased.contains(key))
            .collect();
        for key in candidates {
            erased.insert(key);
            let actor = self.actor.clone();
            let this = cx.entity().downgrade();
            cx.spawn(async move |_, cx| {
                let _ = actor.remove_annotation(PageId(key.0), key.1).await;
                if let Some(this) = this.upgrade() {
                    cx.update_entity(&this, |view: &mut Self, cx| {
                        view.load_annotations(cx);
                        cx.emit(AnnotationEdited);
                    });
                }
            })
            .detach();
        }
    }

    /// Live vector preview of the in-flight gesture, painted after AP layers
    /// and before text selection. Mirrors Swift's draft annotation session.
    pub(crate) fn draft_paint_paths(&self) -> Vec<VectorPaintPath> {
        let zoom = self.zoom;
        let scroll_origin = self.scroll_handle.bounds().origin;
        // Canvas-local paths are painted without the extra +bounds.origin that
        // images receive, so include the scroll view origin here. This is the
        // y-offset fix: mouse points and draft paths now share one origin.
        let inset = self.horizontal_inset() + scroll_origin.x.as_f32();
        let top = scroll_origin.y.as_f32();
        let mut out = Vec::new();

        // Finished-but-uncommitted strokes stay visible, like Swift's
        // DrawingShapeLayer retained by InkDrawingSession after endStroke.
        for edit in &self.draft_edits {
            let Some(frame) = self.frames.get(edit.page.0 as usize) else {
                continue;
            };
            if edit.points.len() < 2 {
                continue;
            }
            let mut builder = PathBuilder::stroke(px((edit.line_width * zoom).max(1.0)));
            push_path(
                &mut builder,
                edit.points
                    .iter()
                    .map(|p| draft_point(p, frame, zoom, inset, top)),
            );
            if let Ok(path) = builder.build() {
                out.push(VectorPaintPath {
                    path,
                    color: Rgba {
                        r: edit.color.0,
                        g: edit.color.1,
                        b: edit.color.2,
                        a: edit.opacity,
                    },
                });
            }
        }

        let color = Rgba {
            r: self.draw_color.0,
            g: self.draw_color.1,
            b: self.draw_color.2,
            a: if self.tool_state.tool() == ToolKind::InkHighlighter {
                self.draw_opacity
            } else {
                1.0
            },
        };
        let width = px((self.draw_line_width * zoom).max(1.0));

        match &self.drawing {
            DrawingDraft::Ink { page, points } if points.len() >= 2 => {
                if let Some(frame) = self.frames.get(*page) {
                    let mut builder = PathBuilder::stroke(width);
                    push_path(
                        &mut builder,
                        points
                            .iter()
                            .map(|point| draft_point(point, frame, zoom, inset, top)),
                    );
                    if let Ok(path) = builder.build() {
                        out.push(VectorPaintPath { path, color });
                    }
                }
            }
            DrawingDraft::Shape { page, start, end } => {
                let Some(frame) = self.frames.get(*page) else {
                    return out;
                };
                let tool = self.tool_state.tool();
                let mut builder = PathBuilder::stroke(width);
                match tool {
                    ToolKind::Rectangle => {
                        let corners = [
                            *start,
                            Vec2::new(end.x, start.y),
                            *end,
                            Vec2::new(start.x, end.y),
                            *start,
                        ];
                        push_path(
                            &mut builder,
                            corners
                                .iter()
                                .map(|p| draft_point(p, frame, zoom, inset, top)),
                        );
                    }
                    ToolKind::Circle => {
                        let cx = (start.x + end.x) / 2.0;
                        let cy = (start.y + end.y) / 2.0;
                        let rx = (end.x - start.x).abs() / 2.0;
                        let ry = (end.y - start.y).abs() / 2.0;
                        let ellipse = (0..=32).map(|index| {
                            let angle = index as f32 * std::f32::consts::TAU / 32.0;
                            draft_point(
                                &Vec2::new(cx + rx * angle.cos(), cy + ry * angle.sin()),
                                frame,
                                zoom,
                                inset,
                                top,
                            )
                        });
                        push_path(&mut builder, ellipse);
                    }
                    ToolKind::Arrow => {
                        let a = draft_point(start, frame, zoom, inset, top);
                        let b = draft_point(end, frame, zoom, inset, top);
                        push_path(&mut builder, [a, b]);
                        let angle = (b.y - a.y).as_f32().atan2((b.x - a.x).as_f32());
                        let head = (width.as_f32() * 4.0).max(8.0);
                        for side in [-0.5f32, 0.5f32] {
                            let turning = angle + std::f32::consts::PI + side;
                            let tip = point(
                                b.x + px(turning.cos() * head),
                                b.y + px(turning.sin() * head),
                            );
                            builder.move_to(b);
                            builder.line_to(tip);
                        }
                    }
                    _ => {
                        push_path(
                            &mut builder,
                            [start, end]
                                .iter()
                                .map(|p| draft_point(p, frame, zoom, inset, top)),
                        );
                    }
                }
                if let Ok(path) = builder.build() {
                    out.push(VectorPaintPath { path, color });
                }
            }
            _ => {}
        }
        out
    }
}

pub(crate) fn draft_point(
    p: &Vec2,
    frame: &arc_pdf_runtime::PageFrame,
    zoom: f32,
    inset: f32,
    top: f32,
) -> Point<Pixels> {
    point(
        px((frame.rect.origin.x + p.x) * zoom + inset),
        px((frame.rect.origin.y + p.y) * zoom + top),
    )
}

pub(crate) fn push_path(
    builder: &mut PathBuilder,
    points: impl IntoIterator<Item = Point<Pixels>>,
) {
    for (index, point) in points.into_iter().enumerate() {
        if index == 0 {
            builder.move_to(point);
        } else {
            builder.line_to(point);
        }
    }
}

fn rect_contains(rect: Rect, point: Vec2) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}
