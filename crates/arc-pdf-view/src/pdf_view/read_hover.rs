//! Read-mode hover state, mirroring Swift `ReadToolController.handleMouseMoved`
//! + `PageView.showHoverDashedOutline`. Hovering a markup/ink/stamp/text
//! annotation in read mode shows a dashed outline (and a note bubble when the
//! annotation has `/Contents`); links and form widgets are handled by the
//! cursor path instead.

use super::PdfView;
use arc_pdf_core::{PageId, Rect, Vec2};
use arc_pdf_engine::AnnotationSubtype;
use gpui::{AppContext, CursorStyle, PathBuilder, Rgba, px};

/// The hit-test result that drives read-mode cursor + hover outline.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadHover {
    pub page: PageId,
    /// Annotation index within the page; stable identity with `PageId`.
    pub index: usize,
    pub subtype: AnnotationSubtype,
    /// Annotation rect in page-local top-left coordinates (px at scale 1).
    pub rect: Rect,
    pub contents: String,
    pub color: (f32, f32, f32),
}

/// Active ink-annotation move gesture in read mode. Mirrors macOS
/// `InkAnnotationSession` + `EditableViewBase.dragState`.
#[derive(Clone, Debug)]
pub struct InkDrag {
    pub page: PageId,
    pub index: usize,
    /// Page-local top-left origin where the drag started.
    pub start: Vec2,
    /// Current page-local top-left point (updated each move).
    pub current: Vec2,
    /// Snapshot of the ink path points in page-local top-left coordinates,
    /// used for the live preview overlay.
    pub points: Vec<Vec2>,
    pub rect: Rect,
    pub line_width: f32,
}

impl InkDrag {
    /// Delta in page-local top-left coordinates (PDF points), from drag start.
    pub fn delta(&self) -> Vec2 {
        Vec2::new(self.current.x - self.start.x, self.current.y - self.start.y)
    }
}

impl PdfView {
    /// Finish the ink drag. A click without movement is not committed
    /// (macOS `ShapeAnnotationView.didChangeFrameInDrag` guard; ink omits it,
    /// but avoiding empty undo entries is strictly better).
    pub(crate) fn finish_ink_drag(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(drag) = self.ink_drag.take() else {
            log::info!("[InkDrag] finish: no active drag");
            return;
        };
        let delta = drag.delta();
        log::info!("[InkDrag] finish delta=({:.2},{:.2}) points={}", delta.x, delta.y, drag.points.len());
        if delta.x.abs() > 0.5 || delta.y.abs() > 0.5 {
            log::info!("[InkDrag] emit InkDragCommitted dy_pdf={:.2}", -delta.y);
            cx.emit(super::InkDragCommitted {
                page: drag.page,
                index: drag.index,
                // Engine works in PDF user space (bottom-left origin): Y flips.
                dx: delta.x,
                dy: -delta.y,
            });
        }
        cx.notify();
    }
}

impl PdfView {
    /// Live preview of the dragged ink: the original strokes translated by the
    /// current pointer delta, painted in the same draft layer as new strokes.
    pub(crate) fn ink_drag_preview_paths(&self) -> Vec<crate::annotation_layer::VectorPaintPath> {
        let Some(drag) = &self.ink_drag else {
            return Vec::new();
        };
        if drag.points.len() < 2 {
            return Vec::new();
        }
        let Some(frame) = self.frames.get(drag.page.0 as usize) else {
            return Vec::new();
        };
        let zoom = self.zoom;
        let scroll_origin = self.scroll_handle.bounds().origin;
        let inset = self.horizontal_inset() + scroll_origin.x.as_f32();
        let top = scroll_origin.y.as_f32();
        let delta = drag.delta();
        let mut builder = PathBuilder::stroke(px((drag.line_width * zoom).max(1.0)));
        super::drawing::push_path(
            &mut builder,
            drag.points.iter().map(|p| {
                super::drawing::draft_point(
                    &Vec2::new(p.x + delta.x, p.y + delta.y),
                    frame,
                    zoom,
                    inset,
                    top,
                )
            }),
        );
        builder
            .build()
            .ok()
            .map(|path| vec![crate::annotation_layer::VectorPaintPath {
                path,
                color: Rgba {
                    r: 0.0,
                    g: 0.478,
                    b: 1.0,
                    a: 0.85,
                },
            }])
            .unwrap_or_default()
    }

    /// Start an ink move gesture (macOS `InkAnnotationSession.begin` starts a
    /// drag immediately on the first click). The ink points are fetched from
    /// the actor asynchronously and filled into the gesture for live preview.
    pub(crate) fn begin_ink_drag(
        &mut self,
        page: PageId,
        index: usize,
        rect: Rect,
        start: Vec2,
        line_width: f32,
        cx: &mut gpui::Context<Self>,
    ) {
        // Install the gesture FIRST so the async points reply (which may
        // arrive within the same frame) finds a matching drag to fill.
        self.ink_drag = Some(InkDrag {
            page,
            index,
            start,
            current: start,
            points: Vec::new(),
            rect,
            line_width,
        });
        cx.notify();
        log::info!(
            "[InkDrag] begin_ink_drag installed page={} index={} rect={:?}",
            page.0, index, rect,
        );

        let actor = self.actor.clone();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let reply = actor.annotation_edit_at(page, index).await;
            log::info!(
                "[InkDrag] points reply page={} index={} result={:?}",
                page.0,
                index,
                reply.as_ref().map(|r| r.as_ref().map(|e| e.as_ref().map(|e| e.points.len()))),
            );
            let Ok(Ok(Some(edit))) = reply else {
                return;
            };
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    // Only install if a drag is still being started on the
                    // same annotation (stale async reply guard).
                    if view
                        .ink_drag
                        .as_ref()
                        .is_some_and(|drag| drag.page == page && drag.index == index)
                    {
                        view.ink_drag.as_mut().unwrap().points = edit.points;
                        log::info!("[InkDrag] points installed len={}", view.ink_drag.as_ref().unwrap().points.len());
                        cx.notify();
                    } else {
                        log::info!("[InkDrag] points DROPPED stale drag (up already?)");
                    }
                });
            }
        })
        .detach();
    }
}

impl ReadHover {
    /// Whether this annotation gets a dashed hover outline in read mode.
    /// Mirrors `ReadToolController.handleMouseMoved` (Swift lines 386-393).
    pub fn shows_outline(&self) -> bool {
        matches!(
            self.subtype,
            AnnotationSubtype::Text
                | AnnotationSubtype::FreeText
                | AnnotationSubtype::Highlight
                | AnnotationSubtype::Strikeout
                | AnnotationSubtype::Underline
                | AnnotationSubtype::Squiggly
                | AnnotationSubtype::Ink
                | AnnotationSubtype::Stamp
        )
    }

    /// Which annotations use the `EditableViewBase`-style border-only rect
    /// instead of a quad/ink outline (Swift `PageView` line 629).
    fn is_border_only(&self) -> bool {
        self.subtype == AnnotationSubtype::Stamp
    }
}

/// Cursor for a hovered annotation in read mode. Mirrors Swift
/// `ReadToolController.cursorForElement` (lines 718-747).
pub fn cursor_subtype(subtype: AnnotationSubtype) -> CursorStyle {
    use arc_pdf_engine::AnnotationSubtype as S;
    match subtype {
        S::Link => CursorStyle::PointingHand,
        S::Text | S::Ink | S::Stamp => CursorStyle::OpenHand,
        S::Highlight | S::Strikeout | S::Underline | S::Squiggly => CursorStyle::Arrow,
        // Widget/other annotations fall through to arrow in macOS.
        _ => CursorStyle::Arrow,
    }
}

impl PdfView {
    /// Hit-test annotations at a page-local top-left point, returning the raw
    /// snapshot (used by click routing in read mode).
    pub(crate) fn read_annotation_snapshot_at(
        &self,
        page: PageId,
        point: Vec2,
    ) -> Option<arc_pdf_engine::AnnotationSnapshot> {
        let height = self.page_sizes.get(page.0 as usize)?.height;
        self.annotation_snapshots
            .iter()
            .rev() // topmost annotation wins
            .find(|snapshot| {
                snapshot.page == page
                    && point.x >= snapshot.rect.origin.x
                    && point.x <= snapshot.rect.origin.x + snapshot.rect.size.width
                    && point.y >= height - snapshot.rect.origin.y - snapshot.rect.size.height
                    && point.y <= height - snapshot.rect.origin.y
            })
            .cloned()
    }

    /// Hit-test annotations at a page-local top-left point. Uses the cached
    /// `annotation_snapshots` (already loaded for visible pages) and the same
    /// rect flip as `EditController::annotation_hover`.
    pub(crate) fn read_annotation_at(&self, page: PageId, point: Vec2) -> Option<ReadHover> {
        let height = self.page_sizes.get(page.0 as usize)?.height;
        self.annotation_snapshots
            .iter()
            .rev() // topmost annotation wins
            .find(|snapshot| {
                snapshot.page == page
                    && point.x >= snapshot.rect.origin.x
                    && point.x <= snapshot.rect.origin.x + snapshot.rect.size.width
                    && point.y >= height - snapshot.rect.origin.y - snapshot.rect.size.height
                    && point.y <= height - snapshot.rect.origin.y
            })
            .map(|snapshot| ReadHover {
                page,
                index: snapshot.index,
                subtype: snapshot.subtype,
                rect: Rect::new(
                    snapshot.rect.origin.x,
                    height - snapshot.rect.origin.y - snapshot.rect.size.height,
                    snapshot.rect.size.width,
                    snapshot.rect.size.height,
                ),
                contents: snapshot.contents.clone(),
                color: snapshot.color,
            })
    }

    /// Paint the read-mode hover dashed outline in view coordinates.
    pub(crate) fn read_hover_path(&self) -> Option<crate::annotation_layer::VectorPaintPath> {
        use gpui::PathBuilder;
        let hover = self.read_hover.as_ref()?;
        if !hover.shows_outline() {
            return None;
        }
        let frame = self.frames.get(hover.page.0 as usize)?;
        let zoom = self.zoom;
        let scroll_origin = self.scroll_handle.bounds().origin;
        let inset = self.horizontal_inset() + scroll_origin.x.as_f32();
        let top = scroll_origin.y.as_f32();

        // macOS margin: 5pt for annotation outlines; for border-only (stamp)
        // use the EditableViewBase total inset of 6pt.
        let margin_pt = if hover.is_border_only() { 6.0 } else { 5.0 };
        let left = (frame.rect.origin.x + hover.rect.origin.x) * zoom + inset - margin_pt * zoom;
        let top_y = (frame.rect.origin.y + hover.rect.origin.y) * zoom + top - margin_pt * zoom;
        let right = left + hover.rect.size.width * zoom + 2.0 * margin_pt * zoom;
        let bottom = top_y + hover.rect.size.height * zoom + 2.0 * margin_pt * zoom;

        let mut builder = PathBuilder::stroke(px(0.6)).dash_array(&[px(4.), px(2.)]);
        Self::rounded_rect(&mut builder, left, top_y, right, bottom, 3.0 * zoom);
        let path = builder.build().ok()?;
        Some(crate::annotation_layer::VectorPaintPath {
            path,
            color: Rgba {
                r: hover.color.0,
                g: hover.color.1,
                b: hover.color.2,
                a: 1.0,
            },
        })
    }
}
