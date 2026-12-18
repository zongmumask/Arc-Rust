//! Send-safe four-phase session and reversible commands for the actor.
//!
//! Sessions and commands carry only owned snapshots. The PDFium worker
//! installs its owned document before executing a command; no raw PDFium
//! handle crosses the actor boundary.

use arc_pdf_comment::{
    annotation_state_at, create_annotation, create_text_markup, move_ink_annotation,
    remove_annotation, remove_text_markup, update_annotation,
};
use arc_pdf_edit::{
    apply_watermark, apply_watermark_group, create_image, remove_object, remove_watermark,
    remove_watermark_group, reorder_object, transform_object, TextEditSnapshot,
};
use arc_pdf_fill_sign::create_fill_sign;
use arc_pdf_organize::{
    delete_page, delete_pages, export_pages, insert_blank_page, insert_page,
    insert_pages_from_bytes, reorder_pages, set_page_rotation,
};
use arc_pdfium::{current_document, Command, CommitPayload, EngineError, PdfSession, Result};

use super::edit::{EditCommand, MarkupEdit};

/// Concrete four-phase session for one watermark edit.
#[derive(Debug)]
pub struct WatermarkSession {
    command: EditCommand,
    guid: String,
}

impl WatermarkSession {
    pub fn new(command: EditCommand) -> Self {
        let guid = match &command {
            EditCommand::AddWatermark(edit) => edit.definition.id.clone(),
            EditCommand::RemoveWatermark(_, guid) => guid.clone(),
            EditCommand::AddWatermarkGroup(edits) | EditCommand::RemoveWatermarkGroup(edits) => {
                edits
                    .first()
                    .map(|edit| edit.definition.id.clone())
                    .unwrap_or_default()
            }
            EditCommand::EditText(edit) => {
                if edit.is_empty() {
                    String::new()
                } else {
                    format!("text:{}", edit.page().0)
                }
            }
        };
        Self { command, guid }
    }

    pub fn guid(&self) -> &str {
        &self.guid
    }
}

impl PdfSession for WatermarkSession {
    type Data = CommitPayload;

    fn is_empty(&self) -> bool {
        self.guid.is_empty()
    }

    fn capture_commit_data(&self) -> Option<Self::Data> {
        (!self.guid.is_empty()).then(|| CommitPayload::new(self.command.clone()))
    }

    fn perform_commit(&self, data: Option<Self::Data>) -> Result<()> {
        let Some(payload) = data else {
            return Ok(());
        };
        let Some(command) = payload.as_any().downcast_ref::<EditCommand>() else {
            return Err(EngineError::new("invalid edit commit payload"));
        };
        match command {
            EditCommand::AddWatermark(edit) => {
                apply_watermark(&edit.to_engine())?;
            }
            EditCommand::RemoveWatermark(page, guid) => {
                remove_watermark(&arc_pdfium::WatermarkSnapshot {
                    page: *page,
                    definition: arc_pdf_model::WatermarkDefinition {
                        id: guid.clone(),
                        ..Default::default()
                    },
                })?;
            }
            EditCommand::AddWatermarkGroup(edits) => {
                let snapshots: Vec<_> = edits.iter().map(|edit| edit.to_engine()).collect();
                apply_watermark_group(&snapshots)?;
            }
            EditCommand::RemoveWatermarkGroup(edits) => {
                let snapshots: Vec<_> = edits.iter().map(|edit| edit.to_engine()).collect();
                remove_watermark_group(&snapshots)?;
            }
            EditCommand::EditText(edit) => {
                let snapshot = TextEditSnapshot {
                    page: edit.page(),
                    before: edit.before.clone(),
                    after: edit.after.clone(),
                };
                let (undo, _) = snapshot.commands();
                undo.execute()?;
            }
        }
        Ok(())
    }

    fn register_commit_undo(&self, _history: &mut arc_pdfium::UndoStack) {
        // The actor's save entry registers the command pair after the engine
        // segment; keep this hook a no-op so no undo can occur inside it.
    }

    fn cleanup(&mut self) {
        // Snapshot-only session: nothing to release.
    }
}

/// Reversible markup creation. The undo command captures the concrete
/// annotation index returned by PDFium so removal does not depend on
/// geometry guessing.
#[derive(Debug)]
pub struct CreateMarkupCommand {
    edit: MarkupEdit,
}

impl CreateMarkupCommand {
    pub fn new(edit: MarkupEdit) -> Self {
        Self { edit }
    }
}

impl Command for CreateMarkupCommand {
    fn label(&self) -> &'static str {
        "Create markup"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.edit.page)?;
        let index = create_text_markup(&page, self.edit.style, &self.edit.quads)?;
        Ok(Box::new(RemoveMarkupCommand {
            page: self.edit.page,
            index,
            edit: self.edit.clone(),
        }))
    }
}

#[derive(Debug)]
struct RemoveMarkupCommand {
    page: arc_pdf_model::PageId,
    index: usize,
    edit: MarkupEdit,
}

impl Command for RemoveMarkupCommand {
    fn label(&self) -> &'static str {
        "Remove markup"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        remove_text_markup(&page, self.index)?;
        Ok(Box::new(CreateMarkupCommand {
            edit: self.edit.clone(),
        }))
    }
}

/// Undo/redo pair for a markup that was just created on the worker.
pub fn markup_commands(edit: &MarkupEdit, index: usize) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(RemoveMarkupCommand {
            page: edit.page,
            index,
            edit: edit.clone(),
        }),
        Box::new(CreateMarkupCommand::new(edit.clone())),
    )
}

/// Reversible drawing-annotation creation.
#[derive(Debug)]
pub struct CreateAnnotationCommand {
    edit: arc_pdf_model::AnnotationEdit,
}

impl Command for CreateAnnotationCommand {
    fn label(&self) -> &'static str {
        self.edit.kind.label()
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.edit.page)?;
        let index = create_annotation(&page, &self.edit)?;
        Ok(Box::new(RemoveAnnotationCommand {
            page: self.edit.page,
            index,
            edit: self.edit.clone(),
        }))
    }
}

#[derive(Debug)]
pub struct RemoveAnnotationCommand {
    page: arc_pdf_model::PageId,
    index: usize,
    edit: arc_pdf_model::AnnotationEdit,
}

impl Command for RemoveAnnotationCommand {
    fn label(&self) -> &'static str {
        "Remove annotation"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        remove_annotation(&page, self.index)?;
        Ok(Box::new(CreateAnnotationCommand {
            edit: self.edit.clone(),
        }))
    }
}

pub fn annotation_commands(
    edit: &arc_pdf_model::AnnotationEdit,
    index: usize,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(RemoveAnnotationCommand {
            page: edit.page,
            index,
            edit: edit.clone(),
        }),
        Box::new(CreateAnnotationCommand { edit: edit.clone() }),
    )
}

/// Reversible edit of an existing annotation's inspector state.
///
/// Each execution snapshots the current state first and returns a command that
/// writes it back, so undo/redo also restores markup subtype conversions.
#[derive(Debug)]
pub struct UpdateAnnotationCommand {
    page: arc_pdf_model::PageId,
    index: usize,
    state: arc_pdf_model::AnnotationState,
}

impl UpdateAnnotationCommand {
    pub fn new(
        page: arc_pdf_model::PageId,
        index: usize,
        state: arc_pdf_model::AnnotationState,
    ) -> Self {
        Self { page, index, state }
    }
}

impl Command for UpdateAnnotationCommand {
    fn label(&self) -> &'static str {
        "Edit annotation"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        let inverse = annotation_state_at(&page, self.index)
            .ok_or_else(|| EngineError::new("annotation not found"))?;
        update_annotation(&page, self.index, &self.state)?;
        Ok(Box::new(Self {
            page: self.page,
            index: self.index,
            state: inverse,
        }))
    }
}

/// Translate an ink annotation; the inverse applies the opposite delta.
/// Mirrors macOS `EditAnnotationAction` for `.setInkStrokes` + `.setRect`.
#[derive(Debug)]
pub struct MoveInkCommand {
    page: arc_pdf_model::PageId,
    index: usize,
    dx: f32,
    dy: f32,
}

impl MoveInkCommand {
    pub fn new(page: arc_pdf_model::PageId, index: usize, dx: f32, dy: f32) -> Self {
        Self {
            page,
            index,
            dx,
            dy,
        }
    }
}

impl Command for MoveInkCommand {
    fn label(&self) -> &'static str {
        "Move ink annotation"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        move_ink_annotation(&page, self.index, self.dx, self.dy)?;
        Ok(Box::new(Self {
            page: self.page,
            index: self.index,
            dx: -self.dx,
            dy: -self.dy,
        }))
    }
}

#[derive(Debug)]
struct CreateFillSignCommand {
    edit: arc_pdf_model::FillSignEdit,
}

impl Command for CreateFillSignCommand {
    fn label(&self) -> &'static str {
        self.edit.tool.label()
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.edit.page)?;
        let index = create_fill_sign(&page, &self.edit)?;
        Ok(Box::new(RemoveFillSignCommand {
            page: self.edit.page,
            index,
            edit: self.edit.clone(),
        }))
    }
}

#[derive(Debug)]
struct RemoveFillSignCommand {
    page: arc_pdf_model::PageId,
    index: usize,
    edit: arc_pdf_model::FillSignEdit,
}

impl Command for RemoveFillSignCommand {
    fn label(&self) -> &'static str {
        "Remove Fill & Sign"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        remove_annotation(&page, self.index)?;
        Ok(Box::new(CreateFillSignCommand {
            edit: self.edit.clone(),
        }))
    }
}

pub fn fillsign_commands(
    edit: &arc_pdf_model::FillSignEdit,
    index: usize,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(RemoveFillSignCommand {
            page: edit.page,
            index,
            edit: edit.clone(),
        }),
        Box::new(CreateFillSignCommand { edit: edit.clone() }),
    )
}

/// Undo pair for a removal performed by the eraser. The snapshot is read from
/// PDFium before deletion, so any annotation we can describe can be restored.
pub fn annotation_removal_commands(
    page: arc_pdf_model::PageId,
    index: usize,
    edit: &arc_pdf_model::AnnotationEdit,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(CreateAnnotationCommand { edit: edit.clone() }),
        Box::new(RemoveAnnotationCommand {
            page,
            index,
            edit: edit.clone(),
        }),
    )
}

#[derive(Debug)]
pub struct CreateImageCommand {
    edit: arc_pdf_edit::ImageEdit,
}

impl Command for CreateImageCommand {
    fn label(&self) -> &'static str {
        "Add image"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.edit.page)?;
        let index = create_image(&page, &self.edit)?;
        Ok(Box::new(RemoveImageCommand {
            edit: self.edit.clone(),
            index,
        }))
    }
}

#[derive(Debug)]
pub struct RemoveImageCommand {
    edit: arc_pdf_edit::ImageEdit,
    index: usize,
}

impl Command for RemoveImageCommand {
    fn label(&self) -> &'static str {
        "Remove image"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.edit.page)?;
        remove_object(&page, self.index)?;
        Ok(Box::new(CreateImageCommand {
            edit: self.edit.clone(),
        }))
    }
}

pub fn image_commands(
    edit: &arc_pdf_edit::ImageEdit,
    index: usize,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(RemoveImageCommand {
            edit: edit.clone(),
            index,
        }),
        Box::new(CreateImageCommand { edit: edit.clone() }),
    )
}

#[derive(Debug)]
pub struct SetObjectMatrixCommand {
    page: arc_pdf_model::PageId,
    index: usize,
    before: arc_pdf_edit::ObjectMatrix,
    after: arc_pdf_edit::ObjectMatrix,
}

impl Command for SetObjectMatrixCommand {
    fn label(&self) -> &'static str {
        "Transform object"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        transform_object(&page, self.index, self.after)?;
        Ok(Box::new(Self {
            page: self.page,
            index: self.index,
            before: self.after,
            after: self.before,
        }))
    }
}

pub fn object_matrix_commands(
    page: arc_pdf_model::PageId,
    index: usize,
    before: arc_pdf_edit::ObjectMatrix,
    after: arc_pdf_edit::ObjectMatrix,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(SetObjectMatrixCommand {
            page,
            index,
            before,
            after,
        }),
        Box::new(SetObjectMatrixCommand {
            page,
            index,
            before: after,
            after: before,
        }),
    )
}

#[derive(Debug)]
pub struct ReorderObjectCommand {
    page: arc_pdf_model::PageId,
    from: usize,
    to: usize,
}

impl Command for ReorderObjectCommand {
    fn label(&self) -> &'static str {
        "Reorder object"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let page = document.page(self.page)?;
        reorder_object(&page, self.from, self.to)?;
        Ok(Box::new(Self {
            page: self.page,
            from: self.to,
            to: self.from,
        }))
    }
}

pub fn reorder_commands(
    page: arc_pdf_model::PageId,
    from: usize,
    to: usize,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(ReorderObjectCommand {
            page,
            from: to,
            to: from,
        }),
        Box::new(ReorderObjectCommand { page, from, to }),
    )
}

#[derive(Debug)]
struct RotatePageCommand {
    index: usize,
    from: i32,
    to: i32,
}

impl Command for RotatePageCommand {
    fn label(&self) -> &'static str {
        "pages.rotate"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        set_page_rotation(document, self.index, self.to)?;
        Ok(Box::new(RotatePageCommand {
            index: self.index,
            from: self.to,
            to: self.from,
        }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct DeletePageCommand {
    index: usize,
}

impl Command for DeletePageCommand {
    fn label(&self) -> &'static str {
        "pages.delete"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let data = delete_page(document, self.index)?;
        Ok(Box::new(InsertPageCommand {
            index: self.index,
            data,
        }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct InsertPageCommand {
    index: usize,
    data: Vec<u8>,
}

impl Command for InsertPageCommand {
    fn label(&self) -> &'static str {
        "pages.insertPage"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        insert_page(document, &self.data, self.index)?;
        Ok(Box::new(DeletePageCommand { index: self.index }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct MovePageCommand {
    order: Vec<i32>,
    inverse: Vec<i32>,
}

impl Command for MovePageCommand {
    fn label(&self) -> &'static str {
        "pages.move"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        reorder_pages(document, &self.order)?;
        Ok(Box::new(MovePageCommand {
            order: self.inverse.clone(),
            inverse: self.order.clone(),
        }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

pub fn rotate_page_commands(
    index: usize,
    from: i32,
    to: i32,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(RotatePageCommand {
            index,
            from: to,
            to: from,
        }),
        Box::new(RotatePageCommand { index, from, to }),
    )
}

pub fn delete_page_commands(index: usize, data: Vec<u8>) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(InsertPageCommand { index, data }),
        Box::new(DeletePageCommand { index }),
    )
}

pub fn move_page_commands(
    old_order: Vec<i32>,
    new_order: Vec<i32>,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(MovePageCommand {
            order: old_order.clone(),
            inverse: new_order.clone(),
        }),
        Box::new(MovePageCommand {
            order: new_order,
            inverse: old_order,
        }),
    )
}

/// Undo of a page insertion. The affected pages are exported first so redo
/// re-imports their current state, even if they were edited after insertion.
#[derive(Debug)]
struct DeletePagesCommand {
    index: usize,
    count: usize,
}

impl Command for DeletePagesCommand {
    fn label(&self) -> &'static str {
        "pages.deletePages"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        let indices: Vec<usize> = (self.index..self.index + self.count).collect();
        let data = export_pages(document, &indices)?;
        delete_pages(document, self.index, self.count)?;
        Ok(Box::new(InsertPagesCommand {
            index: self.index,
            data,
            count: self.count,
        }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

/// Redo of a page insertion (blank, appended or pasted). Re-imports the
/// single in-memory PDF captured by the matching `DeletePagesCommand`.
#[derive(Debug)]
struct InsertPagesCommand {
    index: usize,
    data: Vec<u8>,
    count: usize,
}

impl Command for InsertPagesCommand {
    fn label(&self) -> &'static str {
        "pages.insertPages"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        insert_pages_from_bytes(document, &self.data, self.index, self.count)?;
        Ok(Box::new(DeletePagesCommand {
            index: self.index,
            count: self.count,
        }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

/// Initial redo entry for a newly inserted blank page. After the first undo,
/// the history prefers the freshly exported `InsertPagesCommand` instead.
#[derive(Debug)]
struct InsertBlankPageCommand {
    index: usize,
    width: f32,
    height: f32,
}

impl Command for InsertBlankPageCommand {
    fn label(&self) -> &'static str {
        "pages.insertBlankPage"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let document = current_document()?;
        insert_blank_page(document, self.index, self.width, self.height)?;
        Ok(Box::new(DeletePagesCommand {
            index: self.index,
            count: 1,
        }))
    }

    fn touches_content(&self) -> bool {
        true
    }
}

pub fn insert_blank_page_commands(
    index: usize,
    width: f32,
    height: f32,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(DeletePagesCommand { index, count: 1 }),
        Box::new(InsertBlankPageCommand {
            index,
            width,
            height,
        }),
    )
}

pub fn insert_pages_commands(
    index: usize,
    data: Vec<u8>,
    count: usize,
) -> (Box<dyn Command>, Box<dyn Command>) {
    (
        Box::new(DeletePagesCommand { index, count }),
        Box::new(InsertPagesCommand { index, data, count }),
    )
}

/// Build the symmetric undo/redo pair from one edit snapshot.
pub fn commands_for(command: &EditCommand) -> (Box<dyn Command>, Box<dyn Command>) {
    match command {
        EditCommand::EditText(edit) => {
            let snapshot = TextEditSnapshot {
                page: edit.page(),
                before: edit.before.clone(),
                after: edit.after.clone(),
            };
            snapshot.commands()
        }
        _ => (
            Box::new(ReplayCommand(command.inverse())),
            Box::new(ReplayCommand(command.clone())),
        ),
    }
}

#[derive(Debug)]
struct ReplayCommand(EditCommand);

impl Command for ReplayCommand {
    fn label(&self) -> &'static str {
        match self.0 {
            EditCommand::AddWatermark(_) => "Add watermark",
            EditCommand::RemoveWatermark(_, _) => "Remove watermark",
            EditCommand::AddWatermarkGroup(_) => "Add watermark group",
            EditCommand::RemoveWatermarkGroup(_) => "Remove watermark group",
            EditCommand::EditText(_) => "Edit text",
        }
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let snapshot = match &self.0 {
            EditCommand::AddWatermark(edit) => edit.to_engine(),
            EditCommand::RemoveWatermark(page, guid) => arc_pdfium::WatermarkSnapshot {
                page: *page,
                definition: arc_pdf_model::WatermarkDefinition {
                    id: guid.clone(),
                    ..Default::default()
                },
            },
            EditCommand::AddWatermarkGroup(edits) | EditCommand::RemoveWatermarkGroup(edits) => {
                unreachable!("group replay uses the batch helper: {edits:?}")
            }
            EditCommand::EditText(edit) => {
                let snapshot = TextEditSnapshot {
                    page: edit.page(),
                    before: edit.before.clone(),
                    after: edit.after.clone(),
                };
                let (undo, _) = snapshot.commands();
                return undo.execute();
            }
        };
        match &self.0 {
            EditCommand::AddWatermark(_) => {
                let _ = apply_watermark(&snapshot)?;
            }
            EditCommand::RemoveWatermark(_, _) => {
                let _ = remove_watermark(&snapshot)?;
            }
            EditCommand::AddWatermarkGroup(edits) => {
                let snapshots: Vec<_> = edits.iter().map(|edit| edit.to_engine()).collect();
                let _ = apply_watermark_group(&snapshots)?;
            }
            EditCommand::RemoveWatermarkGroup(edits) => {
                let snapshots: Vec<_> = edits.iter().map(|edit| edit.to_engine()).collect();
                let _ = remove_watermark_group(&snapshots)?;
            }
            EditCommand::EditText(_) => unreachable!("text edits return above"),
        }
        Ok(Box::new(ReplayCommand(self.0.inverse())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{MarkupSubtype, PageId, Rect};
    use arc_pdfium::{with_current_document, PdfiumRuntime};

    fn markup_edit() -> MarkupEdit {
        MarkupEdit {
            page: PageId(0),
            style: arc_pdf_model::MarkupStyle {
                subtype: MarkupSubtype::Highlight,
                color: (1.0, 0.0, 0.0),
            },
            quads: vec![Rect::new(72.0, 640.0, 120.0, 14.0)],
        }
    }

    #[test]
    fn page_insert_undo_redo_restores_page_count() {
        let runtime = PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let document = runtime.open_document(&fixture).expect("open fixture");
        let baseline = document.page_count();

        let (undo, redo) = insert_blank_page_commands(baseline, 240.0, 360.0);
        with_current_document(&document, || {
            redo.execute().expect("insert blank page");
            assert_eq!(document.page_count(), baseline + 1);
            let replay = undo.execute().expect("undo blank insert");
            assert_eq!(document.page_count(), baseline);
            replay.execute().expect("redo blank insert");
            assert_eq!(document.page_count(), baseline + 1);
        });

        let backup = arc_pdf_organize::export_pages(&document, &[0]).expect("export page");
        let (undo, redo) = insert_pages_commands(baseline + 1, backup, 1);
        with_current_document(&document, || {
            redo.execute().expect("insert exported page");
            assert_eq!(document.page_count(), baseline + 2);
            let replay = undo.execute().expect("undo exported insert");
            assert_eq!(document.page_count(), baseline + 1);
            replay.execute().expect("redo exported insert");
            assert_eq!(document.page_count(), baseline + 2);
        });
    }

    #[test]
    fn markup_undo_redo_replay_keeps_annotation_count_symmetric() {
        let runtime = PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let document = runtime.open_document(&fixture).expect("open fixture");
        let edit = markup_edit();
        let baseline = arc_pdf_comment::annotation_snapshots(&document).len();

        let created = with_current_document(&document, || {
            create_text_markup(
                &document.page(edit.page).expect("page"),
                edit.style,
                &edit.quads,
            )
        })
        .expect("create markup");
        assert_eq!(
            arc_pdf_comment::annotation_snapshots(&document).len(),
            baseline + 1
        );
        let (undo, redo) = markup_commands(&edit, created);

        with_current_document(&document, || {
            let replay = undo.execute().expect("undo removes markup");
            assert_eq!(
                arc_pdf_comment::annotation_snapshots(&document).len(),
                baseline
            );
            replay.execute().expect("redo recreates markup");
        });
        assert_eq!(
            arc_pdf_comment::annotation_snapshots(&document).len(),
            baseline + 1
        );

        // The redo replay captured a fresh index; undoing it must work too.
        with_current_document(&document, || {
            let replay = undo.execute().expect("undo after redo");
            assert_eq!(
                arc_pdf_comment::annotation_snapshots(&document).len(),
                baseline
            );
            drop(replay);
            drop(redo);
        });
        assert_eq!(
            arc_pdf_comment::annotation_snapshots(&document).len(),
            baseline
        );
    }
}
