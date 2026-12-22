//! PDFium actor: client handle plus its internal message/worker modules.

pub(crate) mod edit;
mod guard;
pub(crate) mod message;
pub(crate) mod session;
pub(crate) mod types;
mod worker;

pub use guard::{RenderGuard, RenderScope};
pub use types::{ActorError, DocumentInfo};

use arc_pdf_model::{PageId, Rect, Vec2};
use arc_pdfium::Raster;
use futures::channel::{mpsc, oneshot};
use message::Request;
use std::path::{Path, PathBuf};

/// Cloneable client handle. Requests are delivered in order to one dedicated
/// thread that owns the PDFium document.
#[derive(Clone)]
pub struct PdfiumActor {
    sender: mpsc::UnboundedSender<Request>,
}

impl PdfiumActor {
    /// Start the actor on a dedicated OS thread, independent of any GUI framework.
    ///
    /// The worker loop exits once every `PdfiumActor` sender has been dropped.
    pub fn spawn_thread() -> Self {
        let (sender, receiver) = mpsc::unbounded::<Request>();
        std::thread::Builder::new()
            .name("arc-pdfium-actor".to_owned())
            .spawn(move || {
                futures::executor::block_on(worker::run(receiver, PathBuf::new()));
            })
            .expect("failed to spawn pdfium actor thread");
        Self { sender }
    }

    pub fn open(
        &self,
        path: impl AsRef<Path>,
    ) -> oneshot::Receiver<Result<DocumentInfo, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Open {
            path: path.as_ref().to_path_buf(),
            reply,
        });
        receiver
    }

    pub fn outline(&self) -> oneshot::Receiver<Result<Vec<arc_pdfium::OutlineNode>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Outline(reply));
        receiver
    }

    pub fn user_bookmarks(
        &self,
    ) -> oneshot::Receiver<Result<Vec<arc_pdfium::UserBookmark>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::UserBookmarks(reply));
        receiver
    }

    /// Add or remove a bookmark on `page`; the reply is the new state.
    pub fn toggle_user_bookmark(
        &self,
        page: usize,
        title: String,
        top_y: f32,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::ToggleUserBookmark {
            page,
            title,
            top_y,
            reply,
        });
        receiver
    }

    pub fn layers(&self) -> oneshot::Receiver<Result<Vec<message::LayerSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Layers(reply));
        receiver
    }

    pub fn set_layer_visible(
        &self,
        index: usize,
        visible: bool,
    ) -> oneshot::Receiver<Result<(), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::SetLayerVisible {
            index,
            visible,
            reply,
        });
        receiver
    }

    pub fn annotations(
        &self,
    ) -> oneshot::Receiver<Result<Vec<arc_pdfium::AnnotationSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Annotations(reply));
        receiver
    }

    pub fn links(
        &self,
        pages: Vec<PageId>,
    ) -> oneshot::Receiver<Result<Vec<arc_pdfium::LinkSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Links { pages, reply });
        receiver
    }

    /// Snapshot a page's text model on the engine worker. The returned value
    /// is immutable and send-safe; the UI may mutate a clone to build an
    /// `EditText` command.
    pub fn extract_text(
        &self,
        page: PageId,
    ) -> oneshot::Receiver<Result<arc_pdf_model::TextModel, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::ExtractText { page, reply });
        receiver
    }

    /// Apply an edited text model to the page and regenerate its content,
    /// returning the fresh generation snapshot for a region repaint.
    pub fn preview_text(
        &self,
        page: PageId,
        before: arc_pdf_model::TextModel,
        after: arc_pdf_model::TextModel,
    ) -> oneshot::Receiver<Result<edit::EditSnapshot, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::PreviewText {
            page,
            before,
            after,
            reply,
        });
        receiver
    }

    pub fn search(
        &self,
        query: String,
    ) -> oneshot::Receiver<Result<Vec<arc_pdf_search::TextSearchHit>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Search { query, reply });
        receiver
    }

    /// Character index at a page-view point. The worker performs the FPDF
    /// call; only the resulting index crosses the boundary.
    pub fn hit_test_text(
        &self,
        page: PageId,
        point: Vec2,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::HitTestText { page, point, reply });
        receiver
    }

    /// Editable paragraph containing a top-left page point.
    pub fn paragraph_at(
        &self,
        page: PageId,
        point: Vec2,
    ) -> oneshot::Receiver<Result<Option<arc_pdf_edit::ParagraphSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::ParagraphAt { page, point, reply });
        receiver
    }

    /// All editable elements of one page, mirroring Swift's per-page detector.
    pub fn extract_elements(
        &self,
        page: PageId,
    ) -> oneshot::Receiver<Result<Vec<arc_pdf_edit::PageElement>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::ExtractElements { page, reply });
        receiver
    }

    /// Immutable selection snapshot for a character range.
    pub fn select_text(
        &self,
        page: PageId,
        start: usize,
        end: usize,
        generation: u64,
        word: bool,
    ) -> oneshot::Receiver<Result<Option<arc_pdf_model::TextSelection>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::SelectText {
            page,
            start,
            end,
            generation,
            word,
            reply,
        });
        receiver
    }

    /// Create one text markup annotation through the engine worker.
    pub fn create_markup(
        &self,
        edit: edit::MarkupEdit,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateMarkup { edit, reply });
        receiver
    }

    /// Create one drawing annotation through the engine worker.
    pub fn create_annotation(
        &self,
        edit: arc_pdf_model::AnnotationEdit,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateAnnotation { edit, reply });
        receiver
    }

    /// Create one Fill & Sign block and register its undo pair.
    pub fn create_fill_sign(
        &self,
        edit: arc_pdf_model::FillSignEdit,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateFillSign { edit, reply });
        receiver
    }

    /// Rotate one page clockwise.
    pub fn rotate_page(&self, index: usize) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::RotatePage { index, reply });
        receiver
    }

    /// Delete one page; undo restores it from an in-memory single-page PDF.
    pub fn delete_page(&self, index: usize) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::DeletePage { index, reply });
        receiver
    }

    /// Move one page to another position.
    pub fn move_page(&self, from: usize, to: usize) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::MovePage { from, to, reply });
        receiver
    }

    /// Insert a blank page at `index` with `width`/`height` in PDF points.
    pub fn insert_blank_page(
        &self,
        index: usize,
        width: f32,
        height: f32,
    ) -> oneshot::Receiver<Result<message::PagesSnapshot, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::InsertBlankPage {
            index,
            width,
            height,
            reply,
        });
        receiver
    }

    /// Import all pages of `path` at `index`. The reply carries the inserted
    /// count together with the fresh page/generation snapshot.
    pub fn append_pages(
        &self,
        path: impl AsRef<Path>,
        index: usize,
    ) -> oneshot::Receiver<Result<(usize, message::PagesSnapshot), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::AppendPages {
            path: path.as_ref().to_path_buf(),
            index,
            reply,
        });
        receiver
    }

    /// Export selected pages as one in-memory PDF. This is read-only and does
    /// not register an undo command.
    pub fn export_pages(
        &self,
        indices: Vec<usize>,
    ) -> oneshot::Receiver<Result<Vec<u8>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::ExportPages { indices, reply });
        receiver
    }

    /// Insert pages from a clipboard/backup PDF at `index`, validating that
    /// exactly `expected_count` pages were imported.
    pub fn insert_pages_from_bytes(
        &self,
        data: Vec<u8>,
        index: usize,
        expected_count: usize,
    ) -> oneshot::Receiver<Result<message::PagesSnapshot, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::InsertPagesFromBytes {
            data,
            index,
            expected_count,
            reply,
        });
        receiver
    }

    /// Widget snapshot at a page-view point.
    pub fn form_field_at(
        &self,
        page: PageId,
        point: arc_pdf_model::Vec2,
    ) -> oneshot::Receiver<Result<Option<arc_pdfium::FormFieldInfo>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::FormFieldAt { page, point, reply });
        receiver
    }

    /// Write a widget value through the Swift `setTextFieldValue` bridge.
    pub fn set_form_field_value(
        &self,
        page: PageId,
        point: arc_pdf_model::Vec2,
        value: String,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::SetFormFieldValue {
            page,
            point,
            value,
            reply,
        });
        receiver
    }

    /// Flush uncommitted form state before a tool/page switch.
    pub fn reset_form_focus(&self) {
        let _ = self.sender.unbounded_send(Request::ResetFormFocus);
    }

    /// Remove one annotation and register a reversible command for it.
    pub fn remove_annotation(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::RemoveAnnotation { page, index, reply });
        receiver
    }

    /// Apply an edited annotation state (colour, contents, style, quads) and
    /// register a reversible command on the worker.
    pub fn update_annotation(
        &self,
        page: PageId,
        index: usize,
        state: arc_pdf_model::AnnotationState,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::UpdateAnnotation {
            page,
            index,
            state,
            reply,
        });
        receiver
    }

    /// Translate an ink annotation by a page-space delta (top-left origin,
    /// PDF points). Registers a symmetric undo pair on the worker.
    pub fn move_ink_annotation(
        &self,
        page: PageId,
        index: usize,
        dx: f32,
        dy: f32,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::MoveInkAnnotation {
            page,
            index,
            dx,
            dy,
            reply,
        });
        receiver
    }

    pub fn create_image(
        &self,
        edit: arc_pdf_edit::ImageEdit,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateImage { edit, reply });
        receiver
    }

    pub fn create_text(
        &self,
        page: PageId,
        point: Vec2,
        font_size: f32,
    ) -> oneshot::Receiver<Result<(usize, arc_pdf_model::TextModel), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::CreateText {
            page,
            point,
            font_size,
            reply,
        });
        receiver
    }

    pub fn set_object_matrix(
        &self,
        page: PageId,
        index: usize,
        matrix: arc_pdf_edit::ObjectMatrix,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::SetObjectMatrix {
            page,
            index,
            matrix,
            reply,
        });
        receiver
    }

    pub fn remove_object(
        &self,
        edit: arc_pdf_edit::ImageEdit,
        index: usize,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::RemoveObject { edit, index, reply });
        receiver
    }

    pub fn reorder_object(
        &self,
        page: PageId,
        from: usize,
        to: usize,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::ReorderObject {
            page,
            from,
            to,
            reply,
        });
        receiver
    }

    pub fn metadata(&self) -> oneshot::Receiver<Result<DocumentInfo, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Metadata(reply));
        receiver
    }

    pub fn render_page(
        &self,
        page: PageId,
        scale: f32,
        guard: RenderGuard,
    ) -> oneshot::Receiver<Result<Raster, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::RenderPage {
            page,
            scale,
            guard,
            reply,
        });
        receiver
    }

    pub fn render_region(
        &self,
        page: PageId,
        rect: Rect,
        scale: f32,
        guard: RenderGuard,
    ) -> oneshot::Receiver<Result<Option<Raster>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::RenderRegion {
            page,
            rect,
            scale,
            guard,
            reply,
        });
        receiver
    }

    /// Register an active session and return its slot id.
    pub fn begin_session(
        &self,
        command: edit::EditCommand,
    ) -> oneshot::Receiver<Result<u64, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::BeginSession { command, reply });
        receiver
    }

    /// Commit one session through the four-phase protocol.
    pub fn commit_session(
        &self,
        id: u64,
        command: edit::EditCommand,
    ) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CommitSession { id, command, reply });
        receiver
    }

    /// Cancel/end an active session without committing.
    pub fn end_session(&self, id: u64) -> oneshot::Receiver<Result<(), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::EndSession { id, reply });
        receiver
    }

    /// Single write entry: capture, commit, flush, atomic save.
    pub fn save(
        &self,
        path: impl AsRef<Path>,
        sessions: Vec<(u64, edit::EditCommand)>,
    ) -> oneshot::Receiver<Result<types::SaveReport, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Save {
            path: path.as_ref().to_path_buf(),
            sessions,
            reply,
        });
        receiver
    }

    pub fn undo(&self) -> oneshot::Receiver<Result<types::UndoStatus, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Undo(reply));
        receiver
    }

    pub fn redo(&self) -> oneshot::Receiver<Result<types::UndoStatus, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::Redo(reply));
        receiver
    }

    /// Render one annotation AP for the view's annotation layer.
    pub fn render_annotation(
        &self,
        page: PageId,
        index: usize,
        scale: f32,
        guard: RenderGuard,
    ) -> oneshot::Receiver<Result<Option<Raster>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::RenderAnnotation {
            page,
            index,
            scale,
            guard,
            reply,
        });
        receiver
    }

    /// Extract a page image object's transparent rendered bitmap for the
    /// Edit-mode drag overlay (Swift `extractedImage`).
    pub fn extract_image(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<Raster>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::ExtractImage { page, index, reply });
        receiver
    }

    /// Detach an image object for the drag overlay (remove without destroy).
    pub fn detach_image(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::DetachImage { page, index, reply });
        receiver
    }

    /// Reattach a detached image object before writing back its matrix.
    pub fn reattach_image(
        &self,
        page: PageId,
        token: usize,
        index: usize,
    ) -> oneshot::Receiver<Result<(), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::ReattachImage {
            page,
            token,
            index,
            reply,
        });
        receiver
    }

    /// Read the vector geometry backing the annotation's on-screen layer.
    pub fn annotation_geometry(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<arc_pdfium::AnnotationVectorSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::AnnotationGeometry { page, index, reply });
        receiver
    }

    /// Read one annotation's snapshot after an incremental edit.
    pub fn annotation_snapshot_at(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<arc_pdfium::AnnotationSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::AnnotationSnapshotAt { page, index, reply });
        receiver
    }

    /// Read a full annotation state for field-by-field inspector edits.
    pub fn annotation_state_at(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<arc_pdf_model::AnnotationState>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::AnnotationStateAt { page, index, reply });
        receiver
    }

    /// Read an annotation's editable snapshot for a live drag preview.
    pub fn annotation_edit_at(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<arc_pdf_model::AnnotationEdit>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::AnnotationEditAt { page, index, reply });
        receiver
    }

    pub fn edit_snapshot(&self) -> oneshot::Receiver<Result<edit::EditSnapshot, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::EditSnapshot(reply));
        receiver
    }

    /// Query whether the in-memory document has unsaved changes.
    pub fn is_dirty(&self) -> oneshot::Receiver<Result<bool, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::IsDirty(reply));
        receiver
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn actor_boundary_snapshots_are_send() {
        // Compile-time proof that only snapshot values can cross the actor
        // boundary; the raw PDFium document stays pinned to the worker.
        fn assert_send<T: Send>() {}
        assert_send::<crate::actor::edit::EditCommand>();
        assert_send::<crate::actor::edit::EditSnapshot>();
        assert_send::<crate::actor::edit::TextEdit>();
        assert_send::<arc_pdf_model::TextModel>();
        assert_send::<crate::actor::session::WatermarkSession>();
        assert_send::<super::message::PagesSnapshot>();
        assert_send::<Vec<u8>>();
    }

    #[test]
    fn text_edit_inverse_swaps_before_and_after_models() {
        use arc_pdf_model::{GlyphInfo, PageId, Rect, TextModel, TextRun, Vec2};

        let glyph = GlyphInfo::simple(
            b'A' as u32,
            'A',
            Vec2::new(10.0, 10.0),
            Rect::new(10.0, 10.0, 6.0, 12.0),
        );
        let run = TextRun {
            font_name: "Helvetica".into(),
            font_size: 12.0,
            matrix_e: 10.0,
            matrix_f: 10.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            glyphs: vec![glyph],
        };
        let before = TextModel::from_runs(PageId(0), vec![run.clone()]);
        let mut after_run = run;
        after_run.glyphs[0].char_code = b'B' as u32;
        after_run.glyphs[0].semantic_text = "B".into();
        let after = TextModel::from_runs(PageId(0), vec![after_run]);

        let command = super::edit::EditCommand::EditText(Box::new(super::edit::TextEdit {
            before: before.clone(),
            after: after.clone(),
        }));
        assert!(!command.is_empty());
        let inverse = command.inverse();
        match inverse {
            super::edit::EditCommand::EditText(edit) => {
                assert_eq!(edit.before, after);
                assert_eq!(edit.after, before);
            }
            _ => panic!("inverse of text edit must be a text edit"),
        }
    }
}
