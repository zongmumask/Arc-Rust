//! Selection-tool editing of existing vector paths.
//!
//! Mirrors macOS `VectorGraphicEditSession`: the path has no creation button,
//! but the selection tool can hover, select and drag-translate it. The matrix
//! write goes through the actor so undo/redo is symmetric with image edits.

use super::*;

impl PdfWindow {
    pub(super) fn select_page_vector(
        &mut self,
        page: arc_pdf_model::PageId,
        index: usize,
        matrix: arc_pdf_engine::ObjectMatrix,
        point: Vec2,
        cx: &mut Context<Self>,
    ) {
        self.page_vectors.insert((page, index), matrix);
        self.selected_vector = Some((page, index));
        self.vector_drag = Some((point, matrix));
        self.show_inspector_panel(InspectorPanel::Vector, cx);
    }

    /// Paint-only drag preview. The actor is called once on mouse-up so the
    /// page's render generation is not invalidated on every move.
    pub(super) fn move_vector(&mut self, event: &EditActionRequested, cx: &mut Context<Self>) {
        let Some((start, before)) = self.vector_drag else {
            return;
        };
        let Some(key) = self.selected_vector else {
            return;
        };
        let delta = Vec2::new(event.x - start.x, event.y - start.y);
        let candidate = arc_pdf_engine::translated(before, delta);
        let unsnapped = Self::object_rect(candidate);
        let snapped = self.reader.read(cx).snap_edit_rect(event.page, unsnapped);
        let correction = Vec2::new(
            snapped.origin.x - unsnapped.origin.x,
            snapped.origin.y - unsnapped.origin.y,
        );
        let after = arc_pdf_engine::translated(candidate, correction);
        let rect = Self::object_rect(after);
        self.vector_pending = Some((key, after));
        self.reader.update(cx, |reader, cx| {
            reader.set_edit_selection_rect(key.0, rect, cx);
        });
    }

    pub(super) fn commit_vector_drag(&mut self, cx: &mut Context<Self>) {
        let Some((key, after)) = self.vector_pending.take() else {
            return;
        };
        let actor = self.actor.clone();
        let reader = self.reader.downgrade();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let _ = actor.set_object_matrix(key.0, key.1, after).await;
            if let (Some(this), Some(reader)) = (weak.upgrade(), reader.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    if window.page_vectors.contains_key(&key) {
                        window.page_vectors.insert(key, after);
                    }
                    cx.notify();
                });
                cx.update_entity(&reader, |view, cx| view.begin_content_reload(cx));
            }
        })
        .detach();
    }
}
