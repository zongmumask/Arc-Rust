pub(crate) mod edit;
mod guard;
pub(crate) mod message;
pub(crate) mod session;
pub(crate) mod types;
mod worker;

pub use guard::{RenderGuard, RenderScope};
pub use types::{ActorError, DocumentInfo};

use arc_pdf_model::{PageId, Rect, Vec2};
use arc_pdfium::{AnnotationAppearance, Raster};
use futures::channel::{mpsc, oneshot};
use message::Request;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct PdfiumActor {
    sender: mpsc::UnboundedSender<Request>,
}

impl PdfiumActor {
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

    pub fn crop_box_offset(
        &self,
        page: PageId,
    ) -> oneshot::Receiver<Result<(f32, f32), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CropBoxOffset { page, reply });
        receiver
    }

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

    pub fn create_markup(
        &self,
        edit: edit::MarkupEdit,
    ) -> oneshot::Receiver<Result<types::EditReply<Option<usize>>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateMarkup { edit, reply });
        receiver
    }

    pub fn create_annotation(
        &self,
        edit: arc_pdf_model::AnnotationEdit,
    ) -> oneshot::Receiver<Result<types::EditReply<Option<usize>>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateAnnotation { edit, reply });
        receiver
    }

    pub fn create_fill_sign(
        &self,
        edit: arc_pdf_model::FillSignEdit,
    ) -> oneshot::Receiver<Result<types::EditReply<Option<usize>>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::CreateFillSign { edit, reply });
        receiver
    }

    pub fn rotate_page(
        &self,
        index: usize,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::RotatePage { index, reply });
        receiver
    }

    pub fn delete_page(
        &self,
        index: usize,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::DeletePage { index, reply });
        receiver
    }

    pub fn move_page(
        &self,
        from: usize,
        to: usize,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::MovePage { from, to, reply });
        receiver
    }

    pub fn insert_blank_page(
        &self,
        index: usize,
        width: f32,
        height: f32,
    ) -> oneshot::Receiver<Result<types::EditReply<message::PagesSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::InsertBlankPage {
            index,
            width,
            height,
            reply,
        });
        receiver
    }

    pub fn append_pages(
        &self,
        path: impl AsRef<Path>,
        index: usize,
    ) -> oneshot::Receiver<Result<types::EditReply<(usize, message::PagesSnapshot)>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::AppendPages {
            path: path.as_ref().to_path_buf(),
            index,
            reply,
        });
        receiver
    }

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

    pub fn insert_pages_from_bytes(
        &self,
        data: Vec<u8>,
        index: usize,
        expected_count: usize,
    ) -> oneshot::Receiver<Result<types::EditReply<message::PagesSnapshot>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::InsertPagesFromBytes {
            data,
            index,
            expected_count,
            reply,
        });
        receiver
    }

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

    pub fn form_widgets(
        &self,
        page: PageId,
    ) -> oneshot::Receiver<Result<Vec<arc_pdfium::FormWidgetInfo>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::FormWidgets { page, reply });
        receiver
    }

    pub fn set_form_field_value(
        &self,
        page: PageId,
        point: arc_pdf_model::Vec2,
        value: String,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::SetFormFieldValue {
            page,
            point,
            value,
            reply,
        });
        receiver
    }

    pub fn reset_form_focus(&self) {
        let _ = self.sender.unbounded_send(Request::ResetFormFocus);
    }

    pub fn remove_annotation(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::RemoveAnnotation { page, index, reply });
        receiver
    }

    pub fn update_annotation(
        &self,
        page: PageId,
        index: usize,
        state: arc_pdf_model::AnnotationState,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::UpdateAnnotation {
            page,
            index,
            state,
            reply,
        });
        receiver
    }

    pub fn move_ink_annotation(
        &self,
        page: PageId,
        index: usize,
        dx: f32,
        dy: f32,
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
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
    ) -> oneshot::Receiver<Result<types::EditReply<Option<usize>>, ActorError>> {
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
    ) -> oneshot::Receiver<Result<types::EditReply<(usize, arc_pdf_model::TextModel)>, ActorError>>
    {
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
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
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
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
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
    ) -> oneshot::Receiver<Result<types::EditReply<bool>, ActorError>> {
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

    pub fn end_session(&self, id: u64) -> oneshot::Receiver<Result<(), ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self
            .sender
            .unbounded_send(Request::EndSession { id, reply });
        receiver
    }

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

    pub fn render_annotation(
        &self,
        page: PageId,
        index: usize,
        scale: f32,
        guard: RenderGuard,
    ) -> oneshot::Receiver<Result<Option<AnnotationAppearance>, ActorError>> {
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

    pub fn extract_image(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<Raster>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::ExtractImage { page, index, reply });
        receiver
    }

    pub fn detach_image(
        &self,
        page: PageId,
        index: usize,
    ) -> oneshot::Receiver<Result<Option<usize>, ActorError>> {
        let (reply, receiver) = oneshot::channel();
        let _ = self.sender.unbounded_send(Request::DetachImage { page, index, reply });
        receiver
    }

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

    #[test]
    fn squiggly_markup_undo_redo_dirty_and_save_roundtrip() {
        use crate::MarkupEdit;
        use arc_pdf_model::{MarkupStyle, MarkupSubtype, PageId, Rect};
        use futures::executor::block_on;

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let dir = tempfile::tempdir().expect("temp dir");
        let destination = dir.path().join("annotated.pdf");
        std::fs::copy(&fixture, &destination).expect("copy fixture");

        let actor = super::PdfiumActor::spawn_thread();
        block_on(actor.open(&destination))
            .expect("open")
            .expect("document info");
        assert!(!block_on(actor.is_dirty()).expect("is_dirty").expect("ok"));

        let edit = MarkupEdit {
            page: PageId(0),
            style: MarkupStyle {
                subtype: MarkupSubtype::Squiggly,
                color: (0.98, 0.82, 0.25),
            },
            quads: vec![Rect::new(36.55, 35.16, 15.52, 6.97)],
        };
        let created = block_on(actor.create_markup(edit.clone()))
            .expect("create_markup")
            .expect("reply");
        assert!(created.value.is_some());
        assert!(matches!(
            created.outcome,
            crate::EditOutcome::Changed { .. }
        ));
        assert!(block_on(actor.is_dirty()).expect("is_dirty").expect("ok"));
        let annotations = block_on(actor.annotations())
            .expect("annotations")
            .expect("ok");
        assert_eq!(annotations.len(), 1);
        assert_eq!(annotations[0].subtype, arc_pdfium::AnnotationSubtype::Squiggly);

        let undo = block_on(actor.undo()).expect("undo").expect("status");
        assert!(undo.applied);
        assert_eq!(
            undo.impact.as_ref().map(|impact| impact.scope()),
            Some(crate::Scope::Comments)
        );
        let annotations = block_on(actor.annotations())
            .expect("annotations")
            .expect("ok");
        assert!(annotations.is_empty());
        assert!(block_on(actor.is_dirty()).expect("is_dirty").expect("ok"));

        let redo = block_on(actor.redo()).expect("redo").expect("status");
        assert!(redo.applied);
        assert_eq!(
            redo.impact.as_ref().map(|impact| impact.scope()),
            Some(crate::Scope::Comments)
        );
        assert_eq!(redo.generation, undo.generation);
        let annotations = block_on(actor.annotations())
            .expect("annotations")
            .expect("ok");
        assert_eq!(annotations.len(), 1);

        let report = block_on(actor.save(&destination, Vec::new()))
            .expect("save")
            .expect("report");
        assert_eq!(report.outcome.generation, redo.generation);
        assert!(!block_on(actor.is_dirty()).expect("is_dirty").expect("ok"));

        let reopened = super::PdfiumActor::spawn_thread();
        block_on(reopened.open(&destination))
            .expect("reopen")
            .expect("document info");
        let annotations = block_on(reopened.annotations())
            .expect("annotations")
            .expect("ok");
        assert_eq!(annotations.len(), 1);
        assert_eq!(annotations[0].subtype, arc_pdfium::AnnotationSubtype::Squiggly);
    }

    #[test]
    fn failed_form_field_edit_is_unchanged_and_does_not_mark_dirty() {
        use futures::executor::block_on;

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/form.pdf");
        let actor = super::PdfiumActor::spawn_thread();
        block_on(actor.open(&fixture))
            .expect("open")
            .expect("document info");
        let before = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        let reply = block_on(actor.set_form_field_value(
            arc_pdf_model::PageId(0),
            arc_pdf_model::Vec2::new(5.0, 5.0),
            "filled".to_owned(),
        ))
        .expect("form reply")
        .expect("form edit");
        assert!(!reply.value);
        match reply.outcome {
            crate::EditOutcome::Unchanged { generation } => {
                assert_eq!(generation, before.content_generation.0);
            }
            other => panic!("expected unchanged, got {other:?}"),
        }
        assert!(!block_on(actor.is_dirty()).expect("dirty reply").expect("dirty"));
        let after = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert_eq!(after.content_generation.0, before.content_generation.0);
    }

    #[test]
    fn undo_on_empty_history_does_not_advance_generation() {
        use futures::executor::block_on;

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = super::PdfiumActor::spawn_thread();
        block_on(actor.open(&fixture))
            .expect("open")
            .expect("document info");
        let before = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        let status = block_on(actor.undo()).expect("undo reply").expect("status");
        assert!(!status.applied);
        assert!(!status.can_undo);
        assert!(!status.can_redo);
        assert!(status.impact.is_none());
        assert_eq!(status.generation, before.content_generation.0);
        let after = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert_eq!(after.generation, before.generation);
        assert_eq!(after.content_generation.0, before.content_generation.0);
    }

    #[test]
    fn consecutive_actor_undo_and_redo_restore_each_step() {
        use crate::MarkupEdit;
        use arc_pdf_model::{MarkupStyle, MarkupSubtype, PageId, Rect};
        use futures::executor::block_on;

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = super::PdfiumActor::spawn_thread();
        block_on(actor.open(&fixture))
            .expect("open")
            .expect("document info");
        for index in 0..2 {
            let edit = MarkupEdit {
                page: PageId(0),
                style: MarkupStyle {
                    subtype: MarkupSubtype::Highlight,
                    color: (0.98, 0.82, 0.25),
                },
                quads: vec![Rect::new(36.55, 35.16 + index as f32 * 20.0, 15.52, 6.97)],
            };
            block_on(actor.create_markup(edit))
                .expect("create_markup")
                .expect("reply")
                .value
                .expect("index");
        }
        let count = |actor: &super::PdfiumActor| {
            block_on(actor.annotations())
                .expect("annotations")
                .expect("ok")
                .len()
        };
        assert_eq!(count(&actor), 2);
        let first_undo = block_on(actor.undo()).expect("undo").expect("status");
        assert!(first_undo.applied);
        assert_eq!(count(&actor), 1);
        let second_undo = block_on(actor.undo()).expect("undo").expect("status");
        assert!(second_undo.applied);
        assert_eq!(count(&actor), 0);
        assert!(!second_undo.can_undo);
        assert!(second_undo.can_redo);
        let empty_undo = block_on(actor.undo()).expect("undo").expect("status");
        assert!(!empty_undo.applied);
        assert_eq!(empty_undo.generation, second_undo.generation);
        let first_redo = block_on(actor.redo()).expect("redo").expect("status");
        assert!(first_redo.applied);
        assert_eq!(count(&actor), 1);
        let second_redo = block_on(actor.redo()).expect("redo").expect("status");
        assert!(second_redo.applied);
        assert_eq!(count(&actor), 2);
        assert!(!second_redo.can_redo);
    }
}
