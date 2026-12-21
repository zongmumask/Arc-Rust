//! Read-mode hover state, mirroring Swift `ReadToolController.handleMouseMoved`
//! and `PageView.showHoverDashedOutline`. Hovering a markup, ink, stamp or
//! text annotation shows a dashed outline (plus a note bubble when the
//! annotation has `/Contents`). Links and form widgets use the cursor path.

use super::PdfView;
use arc_pdf_engine::{AnnotationSubtype, VectorGeometry};
use arc_pdf_model::{PageId, Rect, Vec2};
use gpui::{px, CursorStyle, Rgba};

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
/// `InkAnnotationSession` + `EditableViewBase.dragState`: the persistent vector
/// layer is translated in place (no throwaway preview), so mouse-up needs no
/// layer rebuild and nothing flickers.
#[derive(Clone, Debug)]
pub struct InkDrag {
    pub page: PageId,
    pub index: usize,
    /// Page-local top-left origin where the drag started.
    pub start: Vec2,
    /// Current page-local top-left point (updated each move).
    pub current: Vec2,
    /// Original ink strokes in PDF page space (bottom-left origin), captured
    /// from the persistent layer at drag start. Each move re-translates these.
    pub original_strokes: Vec<Vec<Vec2>>,
    /// Original /Rect in PDF page space, captured at drag start.
    pub original_pdf_rect: Rect,
    /// Line width of the ink stroke.
    pub line_width: f32,
    /// Stroke colour, used to rebuild the vector layer when translating.
    pub color: arc_pdf_engine::Rgb,
}

impl InkDrag {
    /// Delta in page-local top-left coordinates (PDF points), from drag start.
    pub fn delta(&self) -> Vec2 {
        Vec2::new(self.current.x - self.start.x, self.current.y - self.start.y)
    }

    /// Delta in PDF page space (bottom-left origin): Y axis is flipped.
    pub fn delta_pdf(&self) -> Vec2 {
        let d = self.delta();
        Vec2::new(d.x, -d.y)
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
        log::info!("[InkDrag] finish delta=({:.2},{:.2})", delta.x, delta.y);
        if delta.x.abs() > 0.5 || delta.y.abs() > 0.5 {
            let dpdf = drag.delta_pdf();
            log::info!(
                "[InkDrag] emit InkDragCommitted dx_pdf={:.2} dy_pdf={:.2}",
                dpdf.x,
                dpdf.y
            );
            // The persistent layer already shows the ink at the new position;
            // committing to PDFium keeps it there, so no rebuild is needed.
            cx.emit(super::InkDragCommitted {
                page: drag.page,
                index: drag.index,
                dx: dpdf.x,
                dy: dpdf.y,
            });
        } else {
            // Pure click: restore the layer to its untouched original position.
            self.translate_ink_layer(&drag, Vec2::new(0.0, 0.0));
        }
        cx.notify();
    }
}

impl PdfView {
    /// Translate the persistent vector layer of the dragged ink by `delta_pdf`
    /// (PDF page space). This is the layer the renderer already composites,
    /// so moving it moves the real annotation with no separate preview image.
    /// `delta_pdf` is relative to the drag start; strokes are always rebuilt
    /// from `original_strokes` to avoid accumulation drift.
    pub(crate) fn translate_ink_layer(&mut self, drag: &InkDrag, delta_pdf: Vec2) {
        use crate::annotation_layer::AnnotationLayerKey;
        let selection = crate::annotation_layer::AnnotationSelection {
            page: drag.page,
            index: drag.index,
        };
        let mut target_keys: Vec<AnnotationLayerKey> = self
            .annotation_vector_layers
            .keys()
            .filter(|key| key.selection == selection)
            .copied()
            .collect();
        if target_keys.is_empty() {
            log::info!("[InkDrag] no vector layer for drag (layer not ready?)");
            return;
        }
        for key in target_keys.drain(..) {
            let Some(snapshot) = self.annotation_vector_layers.get(&key).cloned() else {
                continue;
            };
            let translated_strokes: Vec<Vec<Vec2>> = drag
                .original_strokes
                .iter()
                .map(|stroke| {
                    stroke
                        .iter()
                        .map(|p| Vec2::new(p.x + delta_pdf.x, p.y + delta_pdf.y))
                        .collect()
                })
                .collect();
            let new_rect = Rect::new(
                drag.original_pdf_rect.origin.x + delta_pdf.x,
                drag.original_pdf_rect.origin.y + delta_pdf.y,
                drag.original_pdf_rect.size.width,
                drag.original_pdf_rect.size.height,
            );
            let new_snapshot = arc_pdf_engine::AnnotationVectorSnapshot {
                subtype: snapshot.subtype,
                rect: new_rect,
                geometry: VectorGeometry::Ink {
                    strokes: translated_strokes,
                    stroke: Some(drag.color),
                    line_width: drag.line_width,
                },
            };
            self.annotation_vector_layers
                .insert(key, std::sync::Arc::new(new_snapshot));
        }
        // Keep every cached view rect (one per scale bucket) in sync so
        // selection outlines and hit-testing follow the moved annotation.
        let dx = delta_pdf.x;
        let dy = -delta_pdf.y; // PDF -> top-left view
        let base = &drag.original_pdf_rect;
        let height = self
            .page_sizes
            .get(drag.page.0 as usize)
            .map(|s| s.height)
            .unwrap_or(0.0);
        let top = height - base.origin.y - base.size.height;
        let moved_view_rect = Rect::new(
            base.origin.x + dx,
            top + dy,
            base.size.width,
            base.size.height,
        );
        let rect_keys: Vec<_> = self
            .annotation_rects
            .keys()
            .filter(|key| key.selection == selection)
            .copied()
            .collect();
        for key in rect_keys {
            self.annotation_rects.insert(key, moved_view_rect);
        }
        if self.selected_annotation == Some(selection) {
            self.selected_annotation_rect = Some(moved_view_rect);
        }
    }

    /// Start an ink move gesture (macOS `InkAnnotationSession.begin` starts a
    /// drag immediately on the first click). The persistent vector layer's
    /// strokes are captured so every move can translate the real annotation.
    pub(crate) fn begin_ink_drag(
        &mut self,
        page: PageId,
        index: usize,
        start: Vec2,
        line_width: f32,
        color: (f32, f32, f32),
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::annotation_layer::AnnotationSelection;
        let selection = AnnotationSelection { page, index };
        // Capture the original geometry from the persistent vector layer.
        let source = self
            .annotation_vector_layers
            .iter()
            .find(|(key, _)| key.selection == selection)
            .map(|(_, snapshot)| snapshot.as_ref().clone());
        let (original_strokes, original_pdf_rect, stroke_color) =
            match source.as_ref().map(|s| &s.geometry) {
                Some(VectorGeometry::Ink {
                    strokes, stroke, ..
                }) => (
                    strokes.clone(),
                    source.as_ref().unwrap().rect,
                    stroke.unwrap_or(arc_pdf_engine::Rgb {
                        r: color.0,
                        g: color.1,
                        b: color.2,
                    }),
                ),
                _ => {
                    log::info!(
                        "[InkDrag] begin aborted: no ink vector geometry for {:?}",
                        selection
                    );
                    return;
                }
            };

        self.ink_drag = Some(InkDrag {
            page,
            index,
            start,
            current: start,
            original_strokes,
            original_pdf_rect,
            line_width,
            color: stroke_color,
        });
        cx.notify();
        log::info!(
            "[InkDrag] begin page={} index={} strokes={}",
            page.0,
            index,
            self.ink_drag
                .as_ref()
                .map(|d| d.original_strokes.len())
                .unwrap_or(0),
        );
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

    /// Hit-test clickable links at a page-local top-left point. Uses the same
    /// rect flip as `read_annotation_at`; web links are cached before link
    /// annotations so the first match wins, mirroring Swift `elementAt`.
    pub(crate) fn link_at(
        &self,
        page: PageId,
        point: Vec2,
    ) -> Option<arc_pdf_engine::LinkTarget> {
        let height = self.page_sizes.get(page.0 as usize)?.height;
        self.link_snapshots
            .iter()
            .find(|link| {
                link.page == page
                    && point.x >= link.rect.origin.x
                    && point.x <= link.rect.origin.x + link.rect.size.width
                    && point.y >= height - link.rect.origin.y - link.rect.size.height
                    && point.y <= height - link.rect.origin.y
            })
            .map(|link| link.target.clone())
    }

    /// Paint the read-mode hover dashed outline in view coordinates.
    pub(crate) fn read_hover_path(&self) -> Option<crate::annotation_layer::VectorPaintPath> {
        use gpui::PathBuilder;
        // While dragging an ink, macOS hides the hover/selection chrome.
        if self.ink_drag.is_some() {
            return None;
        }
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
