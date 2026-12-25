use arc_pdf_edit::{ImageEdit, ObjectMatrix};
use arc_pdf_model::{AnnotationEdit, AnnotationState, FillSignEdit, PageId, TextModel, Vec2};
use arc_pdf_worker::{
    ActorError, EditOutcome, EditReply, MarkupEdit, PagesSnapshot, PdfiumActor,
    PendingEditOutcome,
};
use futures::channel::oneshot;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub type EditId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PreviewToken(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Markup,
    Annotation,
    FillSign,
    FormField,
    UpdateAnnotation,
    RemoveAnnotation,
    MoveInk,
    RotatePage,
    DeletePage,
    MovePage,
    InsertBlankPage,
    AppendPages,
    InsertPages,
    CreateImage,
    CreateText,
    SetObjectMatrix,
    RemoveObject,
    ReorderObject,
}

impl EditKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Markup => "Markup",
            Self::Annotation => "Annotation",
            Self::FillSign => "Fill & Sign",
            Self::FormField => "Form field",
            Self::UpdateAnnotation => "Edit annotation",
            Self::RemoveAnnotation => "Delete annotation",
            Self::MoveInk => "Move ink",
            Self::RotatePage => "Rotate page",
            Self::DeletePage => "Delete page",
            Self::MovePage => "Move page",
            Self::InsertBlankPage => "Insert blank page",
            Self::AppendPages => "Append pages",
            Self::InsertPages => "Insert pages",
            Self::CreateImage => "Add image",
            Self::CreateText => "Add text",
            Self::SetObjectMatrix => "Transform object",
            Self::RemoveObject => "Remove object",
            Self::ReorderObject => "Reorder object",
        }
    }

    pub fn is_page_structure(self) -> bool {
        matches!(
            self,
            Self::RotatePage
                | Self::DeletePage
                | Self::MovePage
                | Self::InsertBlankPage
                | Self::AppendPages
                | Self::InsertPages
        )
    }
}

pub enum EditRequest {
    Markup(MarkupEdit),
    Annotation(AnnotationEdit),
    FillSign(FillSignEdit),
    FormField {
        page: PageId,
        point: Vec2,
        value: String,
    },
    UpdateAnnotation {
        page: PageId,
        index: usize,
        state: AnnotationState,
    },
    RemoveAnnotation {
        page: PageId,
        index: usize,
    },
    MoveInk {
        page: PageId,
        index: usize,
        dx: f32,
        dy: f32,
    },
    RotatePage(usize),
    DeletePage(usize),
    MovePage {
        from: usize,
        to: usize,
    },
    InsertBlankPage {
        index: usize,
        width: f32,
        height: f32,
    },
    AppendPages {
        path: PathBuf,
        index: usize,
    },
    InsertPagesFromBytes {
        data: Vec<u8>,
        index: usize,
        expected_count: usize,
    },
    CreateImage(ImageEdit),
    CreateText {
        page: PageId,
        point: Vec2,
        font_size: f32,
    },
    SetObjectMatrix {
        page: PageId,
        index: usize,
        matrix: ObjectMatrix,
    },
    RemoveObject {
        edit: ImageEdit,
        index: usize,
    },
    ReorderObject {
        page: PageId,
        from: usize,
        to: usize,
    },
}

impl EditRequest {
    pub fn kind(&self) -> EditKind {
        match self {
            Self::Markup(_) => EditKind::Markup,
            Self::Annotation(_) => EditKind::Annotation,
            Self::FillSign(_) => EditKind::FillSign,
            Self::FormField { .. } => EditKind::FormField,
            Self::UpdateAnnotation { .. } => EditKind::UpdateAnnotation,
            Self::RemoveAnnotation { .. } => EditKind::RemoveAnnotation,
            Self::MoveInk { .. } => EditKind::MoveInk,
            Self::RotatePage(_) => EditKind::RotatePage,
            Self::DeletePage(_) => EditKind::DeletePage,
            Self::MovePage { .. } => EditKind::MovePage,
            Self::InsertBlankPage { .. } => EditKind::InsertBlankPage,
            Self::AppendPages { .. } => EditKind::AppendPages,
            Self::InsertPagesFromBytes { .. } => EditKind::InsertPages,
            Self::CreateImage(_) => EditKind::CreateImage,
            Self::CreateText { .. } => EditKind::CreateText,
            Self::SetObjectMatrix { .. } => EditKind::SetObjectMatrix,
            Self::RemoveObject { .. } => EditKind::RemoveObject,
            Self::ReorderObject { .. } => EditKind::ReorderObject,
        }
    }

    fn send(self, actor: &PdfiumActor) -> Box<dyn ReplyPoller> {
        match self {
            Self::Markup(edit) => mapped(actor.create_markup(edit), |value| {
                EditValue::Index(value)
            }),
            Self::Annotation(edit) => mapped(actor.create_annotation(edit), |value| {
                EditValue::Index(value)
            }),
            Self::FillSign(edit) => mapped(actor.create_fill_sign(edit), |value| {
                EditValue::Index(value)
            }),
            Self::FormField { page, point, value } => {
                mapped(actor.set_form_field_value(page, point, value), EditValue::Bool)
            }
            Self::UpdateAnnotation { page, index, state } => {
                mapped(actor.update_annotation(page, index, state), EditValue::Bool)
            }
            Self::RemoveAnnotation { page, index } => {
                mapped(actor.remove_annotation(page, index), EditValue::Bool)
            }
            Self::MoveInk {
                page,
                index,
                dx,
                dy,
            } => mapped(actor.move_ink_annotation(page, index, dx, dy), EditValue::Bool),
            Self::RotatePage(index) => mapped(actor.rotate_page(index), EditValue::Bool),
            Self::DeletePage(index) => mapped(actor.delete_page(index), EditValue::Bool),
            Self::MovePage { from, to } => {
                mapped(actor.move_page(from, to), EditValue::Bool)
            }
            Self::InsertBlankPage {
                index,
                width,
                height,
            } => mapped(
                actor.insert_blank_page(index, width, height),
                EditValue::Pages,
            ),
            Self::AppendPages { path, index } => {
                mapped(actor.append_pages(path, index), |value| {
                    EditValue::Append(value.0, value.1)
                })
            }
            Self::InsertPagesFromBytes {
                data,
                index,
                expected_count,
            } => mapped(
                actor.insert_pages_from_bytes(data, index, expected_count),
                EditValue::Pages,
            ),
            Self::CreateImage(edit) => mapped(actor.create_image(edit), |value| {
                EditValue::Index(value)
            }),
            Self::CreateText {
                page,
                point,
                font_size,
            } => mapped(actor.create_text(page, point, font_size), |value| {
                EditValue::Text(value.0, value.1)
            }),
            Self::SetObjectMatrix { page, index, matrix } => {
                mapped(actor.set_object_matrix(page, index, matrix), EditValue::Bool)
            }
            Self::RemoveObject { edit, index } => {
                mapped(actor.remove_object(edit, index), EditValue::Bool)
            }
            Self::ReorderObject { page, from, to } => {
                mapped(actor.reorder_object(page, from, to), EditValue::Bool)
            }
        }
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum EditValue {
    None,
    Index(Option<usize>),
    Bool(bool),
    Pages(PagesSnapshot),
    Append(usize, PagesSnapshot),
    Text(usize, TextModel),
}

struct EditResponse {
    value: EditValue,
    outcome: EditOutcome,
}

trait ReplyPoller {
    fn poll(&mut self) -> Option<Result<EditResponse, ActorError>>;
}

struct MappedReply<T> {
    rx: oneshot::Receiver<Result<EditReply<T>, ActorError>>,
    map: fn(T) -> EditValue,
}

impl<T: Send + 'static> ReplyPoller for MappedReply<T> {
    fn poll(&mut self) -> Option<Result<EditResponse, ActorError>> {
        match self.rx.try_recv() {
            Ok(Some(Ok(reply))) => Some(Ok(EditResponse {
                value: (self.map)(reply.value),
                outcome: reply.outcome,
            })),
            Ok(Some(Err(error))) => Some(Err(error)),
            Ok(None) => None,
            Err(_) => Some(Err(ActorError::Closed)),
        }
    }
}

fn mapped<T: Send + 'static>(
    rx: oneshot::Receiver<Result<EditReply<T>, ActorError>>,
    map: fn(T) -> EditValue,
) -> Box<dyn ReplyPoller> {
    Box::new(MappedReply { rx, map })
}

struct EditIntent {
    edit_id: EditId,
    origin: PreviewToken,
    kind: EditKind,
    request: EditRequest,
}

struct InFlightEdit {
    edit_id: EditId,
    origin: PreviewToken,
    kind: EditKind,
    poller: Box<dyn ReplyPoller>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditFailure {
    pub edit_id: EditId,
    pub kind: EditKind,
    pub error: String,
}

impl EditFailure {
    pub fn label(&self) -> String {
        format!("{} (#{}) failed: {}", self.kind.label(), self.edit_id, self.error)
    }
}

#[derive(Debug)]
pub struct CompletedEdit {
    pub edit_id: EditId,
    pub kind: EditKind,
    pub preview_matched: bool,
    pub outcome: PendingEditOutcome,
    pub value: EditValue,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchSummary {
    pub applied: Vec<EditId>,
    pub unchanged: Vec<EditId>,
    pub failed: Vec<EditId>,
}

#[allow(dead_code)]
impl BatchSummary {
    pub fn from_completions(completions: &[CompletedEdit]) -> Self {
        let mut summary = Self::default();
        for completion in completions {
            match completion.outcome {
                PendingEditOutcome::Changed { .. } => summary.applied.push(completion.edit_id),
                PendingEditOutcome::Unchanged { .. } => {
                    summary.unchanged.push(completion.edit_id)
                }
                PendingEditOutcome::Failed { .. } => summary.failed.push(completion.edit_id),
            }
        }
        summary
    }
}

#[derive(Default)]
pub struct PendingEditQueue {
    next_edit_id: EditId,
    next_preview_token: u64,
    unsent: VecDeque<EditIntent>,
    in_flight: VecDeque<InFlightEdit>,
    current_preview: Option<PreviewToken>,
    flush_barrier: Option<EditId>,
    failures: Vec<EditFailure>,
}

#[allow(dead_code)]
impl PendingEditQueue {
    pub fn new() -> Self {
        Self {
            next_edit_id: 1,
            next_preview_token: 1,
            unsent: VecDeque::new(),
            in_flight: VecDeque::new(),
            current_preview: None,
            flush_barrier: None,
            failures: Vec::new(),
        }
    }

    fn allocate_preview_token(&mut self) -> PreviewToken {
        let token = PreviewToken(self.next_preview_token);
        self.next_preview_token = self.next_preview_token.wrapping_add(1).max(1);
        token
    }

    pub fn begin_preview(&mut self) -> PreviewToken {
        let token = self.allocate_preview_token();
        self.current_preview = Some(token);
        token
    }

    pub fn current_preview(&self) -> Option<PreviewToken> {
        self.current_preview
    }

    pub fn clear_preview(&mut self, token: PreviewToken) {
        if self.current_preview == Some(token) {
            self.current_preview = None;
        }
    }

    pub fn enqueue(&mut self, request: EditRequest) -> EditId {
        let origin = self
            .current_preview
            .unwrap_or_else(|| self.allocate_preview_token());
        self.enqueue_with_origin(request, origin)
    }

    pub fn enqueue_with_origin(&mut self, request: EditRequest, origin: PreviewToken) -> EditId {
        let edit_id = self.next_edit_id;
        self.next_edit_id = self.next_edit_id.wrapping_add(1).max(1);
        let kind = request.kind();
        self.unsent.push_back(EditIntent {
            edit_id,
            origin,
            kind,
            request,
        });
        edit_id
    }

    pub fn enqueue_batch(&mut self, requests: Vec<EditRequest>) -> Vec<EditId> {
        requests
            .into_iter()
            .map(|request| self.enqueue(request))
            .collect()
    }

    pub fn next_edit_id(&self) -> EditId {
        self.next_edit_id
    }

    pub fn hold_flush_before(&mut self, boundary: EditId) {
        self.flush_barrier = Some(match self.flush_barrier {
            Some(current) => current.min(boundary),
            None => boundary,
        });
    }

    pub fn release_flush_barrier(&mut self) {
        self.flush_barrier = None;
    }

    pub fn has_unsent(&self) -> bool {
        !self.unsent.is_empty()
    }

    pub fn has_in_flight(&self) -> bool {
        !self.in_flight.is_empty()
    }

    pub fn is_idle(&self) -> bool {
        self.unsent.is_empty() && self.in_flight.is_empty()
    }

    pub fn is_idle_before(&self, boundary: EditId) -> bool {
        !self.unsent.iter().any(|intent| intent.edit_id < boundary)
            && !self.in_flight.iter().any(|edit| edit.edit_id < boundary)
    }

    pub fn in_flight_len(&self) -> usize {
        self.in_flight.len()
    }

    pub fn failures(&self) -> &[EditFailure] {
        &self.failures
    }

    pub fn has_failures(&self) -> bool {
        !self.failures.is_empty()
    }

    pub fn clear_failures(&mut self) {
        self.failures.clear();
    }

    pub fn failure_summary(&self) -> Option<String> {
        self.failure_summary_for(self.failures.iter())
    }

    pub fn failure_summary_before(
        &self,
        boundary: EditId,
        failure_baseline: usize,
    ) -> Option<String> {
        self.failure_summary_for(
            self.failures
                .iter()
                .skip(failure_baseline)
                .filter(|failure| failure.edit_id < boundary),
        )
    }

    fn failure_summary_for<'a>(
        &self,
        failures: impl Iterator<Item = &'a EditFailure>,
    ) -> Option<String> {
        let failures: Vec<&EditFailure> = failures.collect();
        if failures.is_empty() {
            return None;
        }
        let details = failures
            .iter()
            .map(|failure| failure.label())
            .collect::<Vec<_>>()
            .join("; ");
        Some(format!(
            "{} edit(s) not applied: {}",
            failures.len(),
            details
        ))
    }

    pub fn flush(&mut self, actor: &PdfiumActor) {
        while let Some(intent) = self.unsent.front() {
            if self
                .flush_barrier
                .is_some_and(|boundary| intent.edit_id >= boundary)
            {
                break;
            }
            let intent = self.unsent.pop_front().expect("checked front");
            let poller = intent.request.send(actor);
            self.in_flight.push_back(InFlightEdit {
                edit_id: intent.edit_id,
                origin: intent.origin,
                kind: intent.kind,
                poller,
            });
        }
    }

    pub fn poll(&mut self) -> Vec<CompletedEdit> {
        let mut completed = Vec::new();
        while let Some(mut edit) = self.in_flight.pop_front() {
            let Some(result) = edit.poller.poll() else {
                self.in_flight.push_front(edit);
                break;
            };
            let (value, outcome) = match result {
                Ok(response) => {
                    let outcome = match response.outcome {
                        EditOutcome::Changed { impact, generation } => {
                            PendingEditOutcome::Changed { impact, generation }
                        }
                        EditOutcome::Unchanged { generation } => {
                            PendingEditOutcome::Unchanged { generation }
                        }
                    };
                    (response.value, outcome)
                }
                Err(error) => (
                    EditValue::None,
                    PendingEditOutcome::Failed {
                        error: error.to_string(),
                    },
                ),
            };
            let preview_matched = self.current_preview == Some(edit.origin);
            if preview_matched {
                self.current_preview = None;
            }
            if let PendingEditOutcome::Failed { error } = &outcome {
                self.failures.push(EditFailure {
                    edit_id: edit.edit_id,
                    kind: edit.kind,
                    error: error.clone(),
                });
            }
            completed.push(CompletedEdit {
                edit_id: edit.edit_id,
                kind: edit.kind,
                preview_matched,
                outcome,
                value,
            });
        }
        completed
    }

    pub fn wait_idle_blocking(
        &mut self,
        actor: &PdfiumActor,
        timeout: Duration,
    ) -> Result<Vec<CompletedEdit>, String> {
        self.flush(actor);
        let deadline = Instant::now() + timeout;
        let mut completed = Vec::new();
        loop {
            completed.extend(self.poll());
            if self.is_idle() {
                return Ok(completed);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "timed out waiting for edits ({} in flight, {} unsent)",
                    self.in_flight.len(),
                    self.unsent.len()
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn discard_all(&mut self) {
        self.unsent.clear();
        self.in_flight.clear();
        self.current_preview = None;
        self.flush_barrier = None;
        self.failures.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{MarkupStyle, MarkupSubtype, Rect};
    use futures::executor::block_on;
    use std::path::PathBuf;

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf")
    }

    fn open_actor() -> PdfiumActor {
        let actor = PdfiumActor::spawn_thread();
        block_on(actor.open(fixture()))
            .expect("open reply")
            .expect("document info");
        actor
    }

    fn markup(page: u32) -> EditRequest {
        EditRequest::Markup(MarkupEdit {
            page: PageId(page),
            style: MarkupStyle {
                subtype: MarkupSubtype::Highlight,
                color: (0.98, 0.82, 0.25),
            },
            quads: vec![Rect::new(36.55, 35.16, 15.52, 6.97)],
        })
    }

    fn wait_idle(queue: &mut PendingEditQueue, actor: &PdfiumActor) -> Vec<CompletedEdit> {
        queue
            .wait_idle_blocking(actor, Duration::from_secs(5))
            .expect("edits settle")
    }

    #[test]
    fn queue_assigns_monotonic_ids_and_preserves_fifo_order() {
        let actor = open_actor();
        let mut queue = PendingEditQueue::new();
        let first = queue.enqueue(markup(0));
        let second = queue.enqueue(markup(0));
        assert!(second > first);
        assert!(queue.has_unsent());
        assert!(!queue.is_idle());
        let completions = wait_idle(&mut queue, &actor);
        assert_eq!(completions.len(), 2);
        assert_eq!(completions[0].edit_id, first);
        assert_eq!(completions[1].edit_id, second);
        for completion in &completions {
            match &completion.outcome {
                PendingEditOutcome::Changed { impact, .. } => {
                    assert_eq!(impact.scope(), arc_pdf_worker::Scope::Comments);
                    assert_eq!(
                        impact.page_list(),
                        Some(&[PageId(0)][..])
                    );
                }
                other => panic!("expected changed, got {other:?}"),
            }
        }
    }

    #[test]
    fn reply_only_clears_matching_preview_token() {
        let actor = open_actor();
        let mut queue = PendingEditQueue::new();
        let first_preview = queue.begin_preview();
        let first = queue.enqueue(markup(0));
        queue.flush(&actor);

        let second_preview = queue.begin_preview();
        assert_ne!(first_preview, second_preview);

        let mut completions = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while completions.is_empty() && Instant::now() < deadline {
            completions.extend(queue.poll());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(completions.len(), 1);
        assert_eq!(completions[0].edit_id, first);
        assert_eq!(queue.current_preview(), Some(second_preview));

        let second = queue.enqueue(markup(0));
        queue.flush(&actor);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut second_completions = Vec::new();
        while second_completions.is_empty() && Instant::now() < deadline {
            second_completions.extend(queue.poll());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(second_completions.len(), 1);
        assert_eq!(second_completions[0].edit_id, second);
        assert_eq!(queue.current_preview(), None);
    }

    #[test]
    fn unchanged_and_failed_replies_are_distinguished_and_preview_clears_on_failure() {
        let actor = open_actor();
        let mut queue = PendingEditQueue::new();
        let token = queue.begin_preview();
        let missing = queue.enqueue(EditRequest::RemoveAnnotation {
            page: PageId(0),
            index: 999,
        });
        let bad_page = queue.enqueue(markup(999));
        let completions = wait_idle(&mut queue, &actor);
        assert_eq!(completions.len(), 2);
        assert_eq!(completions[0].edit_id, missing);
        assert!(matches!(
            completions[0].outcome,
            PendingEditOutcome::Unchanged { .. }
        ));
        assert_eq!(completions[1].edit_id, bad_page);
        assert!(matches!(
            completions[1].outcome,
            PendingEditOutcome::Failed { .. }
        ));
        assert_eq!(queue.current_preview(), None);
        assert_eq!(queue.failures().len(), 1);
        assert_eq!(queue.failures()[0].edit_id, bad_page);
        assert_eq!(queue.failures()[0].kind, EditKind::Markup);
        let summary = queue.failure_summary().expect("failure summary");
        assert!(summary.contains("Markup"));
        assert!(summary.contains(&format!("#{bad_page}")));
        let _ = token;
    }

    #[test]
    fn batch_executes_item_by_item_and_records_partial_success() {
        let actor = open_actor();
        let mut queue = PendingEditQueue::new();
        let ids = queue.enqueue_batch(vec![markup(0), markup(999), markup(0)]);
        assert_eq!(ids.len(), 3);
        let completions = wait_idle(&mut queue, &actor);
        assert_eq!(completions.len(), 3);
        let summary = BatchSummary::from_completions(&completions);
        assert_eq!(summary.applied, vec![ids[0], ids[2]]);
        assert!(summary.unchanged.is_empty());
        assert_eq!(summary.failed, vec![ids[1]]);
        assert_eq!(queue.failures().len(), 1);
    }

    #[test]
    fn history_barrier_flushes_unsent_edits_before_returning() {
        let actor = open_actor();
        let mut queue = PendingEditQueue::new();
        let edit = queue.enqueue(markup(0));
        assert!(queue.has_unsent());
        let completions = wait_idle(&mut queue, &actor);
        assert_eq!(completions.len(), 1);
        assert_eq!(completions[0].edit_id, edit);
        assert!(queue.is_idle());
        assert!(!queue.has_unsent());
        assert!(!queue.has_in_flight());
    }

    #[test]
    fn discard_drops_unsent_and_inflight_edits_and_failures() {
        let actor = open_actor();
        let mut queue = PendingEditQueue::new();
        let _ = queue.enqueue(markup(999));
        let completions = wait_idle(&mut queue, &actor);
        assert_eq!(completions.len(), 1);
        assert!(queue.has_failures());
        let _ = queue.enqueue(markup(0));
        queue.discard_all();
        assert!(queue.is_idle());
        assert!(!queue.has_failures());
        assert_eq!(queue.current_preview(), None);
    }
}
