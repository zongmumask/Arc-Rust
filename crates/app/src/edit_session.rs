use arc_pdf_model::{PageId, TextModel};
use arc_pdf_worker::{
    ActorError, EditCommand, EditSnapshot, PdfiumActor, SaveReport, TextEdit, UndoStatus,
};
use futures::channel::oneshot;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub enum TextFormatChange {
    FontName(String),
    FontSize(f32),
}

struct PendingPreview {
    model: TextModel,
    rx: oneshot::Receiver<Result<EditSnapshot, ActorError>>,
}

#[derive(Clone)]
struct SaveIntent {
    path: PathBuf,
    model: TextModel,
}

struct PendingSave {
    path: PathBuf,
    model: TextModel,
    rx: oneshot::Receiver<Result<SaveReport, ActorError>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryAction {
    Undo,
    Redo,
}

struct PendingHistory {
    action: HistoryAction,
    rx: oneshot::Receiver<Result<UndoStatus, ActorError>>,
}

#[derive(Debug)]
enum SessionEvent {
    Started,
    BeginFailed(String),
    Ended,
    Cancelled,
    PreviewApplied,
    PreviewFailed(String),
    SaveSucceeded { generation: u64 },
    SaveFailed(String),
    HistoryApplied(UndoStatus),
    HistoryFailed(String),
    CommitFailed(String),
}

fn rebase_local_edits(old: &TextModel, edited: &TextModel, target: &TextModel) -> TextModel {
    if old.page != edited.page
        || old.page != target.page
        || old.characters.len() != edited.characters.len()
        || old.characters.len() != target.characters.len()
        || old.objects.len() != edited.objects.len()
        || old.objects.len() != target.objects.len()
    {
        return edited.clone();
    }
    let mut merged = target.clone();
    for index in 0..old.objects.len() {
        if edited.objects[index].font_name != old.objects[index].font_name {
            let font_name = edited.objects[index].font_name.clone();
            merged.objects[index].font_name = font_name.clone();
            for (char_index, character) in merged.characters.iter_mut().enumerate() {
                if edited
                    .characters
                    .get(char_index)
                    .is_some_and(|edited_char| {
                        edited_char.object_index == old.objects[index].object_index
                    })
                {
                    character.font_name = font_name.clone();
                }
            }
        }
        if edited.objects[index].font_size != old.objects[index].font_size {
            let font_size = edited.objects[index].font_size;
            merged.objects[index].font_size = font_size;
            for (char_index, character) in merged.characters.iter_mut().enumerate() {
                if edited
                    .characters
                    .get(char_index)
                    .is_some_and(|edited_char| {
                        edited_char.object_index == old.objects[index].object_index
                    })
                {
                    character.font_size = font_size;
                }
            }
        }
    }
    for index in 0..old.characters.len() {
        let old_char = &old.characters[index];
        let edited_char = &edited.characters[index];
        let merged_char = &mut merged.characters[index];
        if edited_char.char_code != old_char.char_code {
            merged_char.char_code = edited_char.char_code;
        }
        if edited_char.semantic_text != old_char.semantic_text {
            merged_char.semantic_text = edited_char.semantic_text.clone();
        }
        if edited_char.semantic_source != old_char.semantic_source {
            merged_char.semantic_source = edited_char.semantic_source;
        }
        if edited_char.font_name != old_char.font_name {
            merged_char.font_name = edited_char.font_name.clone();
        }
        if edited_char.font_size != old_char.font_size {
            merged_char.font_size = edited_char.font_size;
        }
    }
    if !merged.is_order_isomorphic() {
        return edited.clone();
    }
    merged
}

impl SessionEvent {
    fn message(&self) -> String {
        match self {
            Self::Started => "Text session started".to_owned(),
            Self::BeginFailed(error) => format!("Text session failed: {error}"),
            Self::Ended => "Text session ended".to_owned(),
            Self::Cancelled => "Text session cancelled".to_owned(),
            Self::PreviewApplied => "Text preview updated".to_owned(),
            Self::PreviewFailed(error) => format!("Text preview failed: {error}"),
            Self::SaveSucceeded { .. } => "Saved document".to_owned(),
            Self::SaveFailed(error) => format!("Save failed: {error}"),
            Self::HistoryApplied(status) => format!(
                "History applied={} can_undo={} can_redo={}",
                status.applied, status.can_undo, status.can_redo
            ),
            Self::HistoryFailed(error) => format!("History failed: {error}"),
            Self::CommitFailed(error) => format!("Text commit failed: {error}"),
        }
    }
}

pub struct TextEditSession {
    before: TextModel,
    current: TextModel,
    confirmed: TextModel,
    saved: TextModel,
    undo_models: Vec<TextModel>,
    redo_models: Vec<TextModel>,
    object_index: usize,
    session_id: Option<u64>,
    ending: bool,
    closed: bool,
    cancel_requested: bool,
    commit_requested: bool,
    begin_rx: Option<oneshot::Receiver<Result<u64, ActorError>>>,
    preview: Option<PendingPreview>,
    preview_wanted: bool,
    save_requested: Option<SaveIntent>,
    save_rx: Option<PendingSave>,
    history_rx: Option<PendingHistory>,
    pending_history: VecDeque<HistoryAction>,
    last_saved_path: Option<PathBuf>,
    pub last_generation: Option<u64>,
}

impl TextEditSession {
    pub fn new(model: TextModel, object_index: usize) -> Self {
        Self {
            before: model.clone(),
            current: model.clone(),
            confirmed: model.clone(),
            saved: model,
            undo_models: Vec::new(),
            redo_models: Vec::new(),
            object_index,
            session_id: None,
            ending: false,
            closed: false,
            cancel_requested: false,
            commit_requested: false,
            begin_rx: None,
            preview: None,
            preview_wanted: false,
            save_requested: None,
            save_rx: None,
            history_rx: None,
            pending_history: VecDeque::new(),
            last_saved_path: None,
            last_generation: None,
        }
    }

    pub fn page(&self) -> PageId {
        self.before.page
    }

    pub fn begin(&mut self, actor: &PdfiumActor) {
        if self.closed || self.ending || self.begin_rx.is_some() || self.session_id.is_some() {
            return;
        }
        let command = EditCommand::EditText(Box::new(TextEdit {
            before: self.before.clone(),
            after: self.current.clone(),
        }));
        self.begin_rx = Some(actor.begin_session(command));
    }

    pub fn apply(&mut self, change: TextFormatChange) -> Result<(), String> {
        if self.closed || self.ending || self.cancel_requested || self.commit_requested {
            return Err("text session is closed".to_owned());
        }
        let mut next = self.current.clone();
        match change {
            TextFormatChange::FontName(name) => {
                for character in &mut next.characters {
                    if character.object_index == self.object_index {
                        character.font_name = name.clone();
                    }
                }
                for object in &mut next.objects {
                    if object.object_index == self.object_index {
                        object.font_name = name.clone();
                    }
                }
            }
            TextFormatChange::FontSize(size) => {
                for character in &mut next.characters {
                    if character.object_index == self.object_index {
                        character.font_size = size;
                    }
                }
                for object in &mut next.objects {
                    if object.object_index == self.object_index {
                        object.font_size = size;
                    }
                }
            }
        }
        if !next.is_order_isomorphic() {
            return Err("text model violates order isomorphism".to_owned());
        }
        self.current = next;
        Ok(())
    }

    fn send_preview(&mut self, actor: &PdfiumActor, target: TextModel) -> bool {
        if self.closed || self.ending || self.preview.is_some() || target == self.confirmed {
            return false;
        }
        let rx = actor.preview_text(self.page(), self.confirmed.clone(), target.clone());
        self.preview = Some(PendingPreview { model: target, rx });
        true
    }

    pub fn preview(&mut self, actor: &PdfiumActor) {
        if self.closed || self.ending || self.cancel_requested || self.commit_requested {
            return;
        }
        self.preview_wanted = true;
        let _ = self.drive(actor);
    }

    pub fn save(&mut self, actor: &PdfiumActor, path: &Path) -> bool {
        if self.closed
            || self.cancel_requested
            || self.commit_requested
            || self.save_requested.is_some()
            || self.save_rx.is_some()
        {
            return false;
        }
        self.save_requested = Some(SaveIntent {
            path: path.to_path_buf(),
            model: self.current.clone(),
        });
        self.preview_wanted = false;
        let _ = self.drive(actor);
        true
    }

    pub fn save_blocking(&mut self, actor: &PdfiumActor, path: &Path) -> Result<u64, String> {
        if !self.save(actor, path) {
            return Err("Text save could not start".to_owned());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = self.poll_event(actor) {
                match event {
                    SessionEvent::SaveSucceeded { generation } => return Ok(generation),
                    SessionEvent::SaveFailed(error) => return Err(format!("Save failed: {error}")),
                    SessionEvent::CommitFailed(error) => {
                        return Err(format!("Text commit failed: {error}"))
                    }
                    SessionEvent::PreviewFailed(error) => {
                        return Err(format!("Text preview failed: {error}"))
                    }
                    _ => {}
                }
            }
            if self.closed {
                return Err("Text session closed before save completed".to_owned());
            }
            if Instant::now() >= deadline {
                return Err("Save timed out".to_owned());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn undo(&mut self, actor: &PdfiumActor) {
        if self.closed || self.cancel_requested || self.commit_requested {
            return;
        }
        self.pending_history.push_back(HistoryAction::Undo);
        let _ = self.drive(actor);
    }

    pub fn redo(&mut self, actor: &PdfiumActor) {
        if self.closed || self.cancel_requested || self.commit_requested {
            return;
        }
        self.pending_history.push_back(HistoryAction::Redo);
        let _ = self.drive(actor);
    }

    pub fn commit_and_end(&mut self, actor: &PdfiumActor) -> bool {
        if self.closed {
            return true;
        }
        if self.cancel_requested {
            return false;
        }
        if self.current == self.confirmed
            && self.preview.is_none()
            && self.save_requested.is_none()
            && self.save_rx.is_none()
            && self.history_rx.is_none()
            && self.pending_history.is_empty()
        {
            return self.end_slot(actor);
        }
        self.commit_requested = true;
        self.preview_wanted = false;
        self.pending_history.clear();
        let _ = self.drive(actor);
        self.closed
    }

    pub fn commit_and_end_blocking(&mut self, actor: &PdfiumActor) -> Result<(), String> {
        if self.commit_and_end(actor) {
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = self.poll_event(actor) {
                match event {
                    SessionEvent::Ended | SessionEvent::Cancelled => return Ok(()),
                    SessionEvent::CommitFailed(error) => {
                        return Err(format!("Text commit failed: {error}"))
                    }
                    SessionEvent::BeginFailed(error) => return Err(error),
                    _ => {}
                }
            }
            if self.closed {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("Text session end timed out".to_owned());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn cancel(&mut self, actor: &PdfiumActor) -> bool {
        if self.closed {
            return true;
        }
        self.cancel_requested = true;
        self.preview_wanted = false;
        self.save_requested = None;
        self.pending_history.clear();
        self.commit_requested = false;
        let _ = self.poll_event(actor);
        if self.closed {
            return true;
        }
        if self.preview.is_some() || self.save_rx.is_some() || self.history_rx.is_some() {
            return false;
        }
        self.current = self.confirmed.clone();
        self.end_slot(actor)
    }

    fn end_slot(&mut self, actor: &PdfiumActor) -> bool {
        if self.session_id.is_none() {
            if let Some(mut rx) = self.begin_rx.take() {
                match rx.try_recv() {
                    Ok(Some(Ok(id))) => self.session_id = Some(id),
                    Ok(Some(Err(_))) => {}
                    Ok(None) => self.begin_rx = Some(rx),
                    Err(_) => {}
                }
            }
        }
        if let Some(id) = self.session_id.take() {
            drop(actor.end_session(id));
            self.ending = false;
            self.closed = true;
            true
        } else if self.begin_rx.is_some() {
            self.ending = true;
            false
        } else {
            self.ending = false;
            self.closed = true;
            true
        }
    }

    #[cfg(test)]
    pub fn is_ending(&self) -> bool {
        self.ending
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn has_local_changes(&self) -> bool {
        !self.closed
            && (self.current != self.confirmed
                || self.preview.is_some()
                || self.save_requested.is_some()
                || self.save_rx.is_some())
    }

    #[cfg(test)]
    pub fn replace_current_for_test(&mut self, model: TextModel) {
        self.current = model;
    }

    pub fn take_saved_path(&mut self) -> Option<PathBuf> {
        self.last_saved_path.take()
    }

    fn drive(&mut self, actor: &PdfiumActor) -> Option<SessionEvent> {
        if self.closed {
            return None;
        }
        if self.cancel_requested {
            if self.preview.is_some() || self.save_rx.is_some() || self.history_rx.is_some() {
                return None;
            }
            self.current = self.confirmed.clone();
            self.save_requested = None;
            self.pending_history.clear();
            self.preview_wanted = false;
            let closed = self.end_slot(actor);
            return closed.then_some(SessionEvent::Cancelled);
        }
        if self.history_rx.is_some() {
            return None;
        }
        if self.save_rx.is_some() {
            return None;
        }
        if let Some(intent) = self.save_requested.clone() {
            if self.preview.is_some() {
                return None;
            }
            if self.confirmed != intent.model {
                self.send_preview(actor, intent.model.clone());
                return None;
            }
            self.save_requested = None;
            let rx = actor.save(&intent.path, Vec::new());
            self.save_rx = Some(PendingSave {
                path: intent.path,
                model: intent.model,
                rx,
            });
            return None;
        }
        if self.commit_requested {
            if self.preview.is_some() {
                return None;
            }
            if self.current != self.confirmed {
                self.send_preview(actor, self.current.clone());
                return None;
            }
            self.commit_requested = false;
            let closed = self.end_slot(actor);
            return closed.then_some(SessionEvent::Ended);
        }
        if let Some(action) = self.pending_history.front().copied() {
            if self.preview.is_some() {
                return None;
            }
            if self.current != self.confirmed {
                self.send_preview(actor, self.current.clone());
                return None;
            }
            self.pending_history.pop_front();
            let rx = match action {
                HistoryAction::Undo => actor.undo(),
                HistoryAction::Redo => actor.redo(),
            };
            self.history_rx = Some(PendingHistory { action, rx });
            return None;
        }
        if self.preview_wanted {
            if self.preview.is_some() {
                return None;
            }
            if self.current != self.confirmed {
                self.send_preview(actor, self.current.clone());
            } else {
                self.preview_wanted = false;
            }
        }
        None
    }

    fn handle_preview_failure(&mut self, actor: &PdfiumActor, error: String) -> SessionEvent {
        self.preview_wanted = false;
        if self.cancel_requested {
            let _ = self.drive(actor);
            return SessionEvent::PreviewFailed(error);
        }
        if self.save_requested.take().is_some() {
            return SessionEvent::SaveFailed(format!("text preview failed: {error}"));
        }
        if self.commit_requested {
            self.commit_requested = false;
            return SessionEvent::CommitFailed(format!("text preview failed: {error}"));
        }
        if !self.pending_history.is_empty() {
            self.pending_history.clear();
            return SessionEvent::PreviewFailed(format!(
                "{error} (pending history action cancelled)"
            ));
        }
        SessionEvent::PreviewFailed(error)
    }

    fn poll_event(&mut self, actor: &PdfiumActor) -> Option<SessionEvent> {
        if self.closed {
            return None;
        }
        if let Some(mut rx) = self.begin_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(id))) => {
                    if self.ending {
                        drop(actor.end_session(id));
                        self.ending = false;
                        self.closed = true;
                        return Some(SessionEvent::Ended);
                    }
                    self.session_id = Some(id);
                    let _ = self.drive(actor);
                    return Some(SessionEvent::Started);
                }
                Ok(Some(Err(error))) => {
                    self.ending = false;
                    self.closed = true;
                    return Some(SessionEvent::BeginFailed(error.to_string()));
                }
                Ok(None) => self.begin_rx = Some(rx),
                Err(_) => {
                    self.ending = false;
                    self.closed = true;
                }
            }
        }
        if let Some(mut pending) = self.preview.take() {
            match pending.rx.try_recv() {
                Ok(Some(Ok(snapshot))) => {
                    let previous = std::mem::replace(&mut self.confirmed, pending.model.clone());
                    self.undo_models.push(previous);
                    self.redo_models.clear();
                    self.last_generation = Some(snapshot.generation);
                    if self.cancel_requested {
                        self.current = self.confirmed.clone();
                    }
                    if let Some(event) = self.drive(actor) {
                        return Some(event);
                    }
                    return Some(SessionEvent::PreviewApplied);
                }
                Ok(Some(Err(error))) => {
                    return Some(self.handle_preview_failure(actor, error.to_string()));
                }
                Ok(None) => self.preview = Some(pending),
                Err(_) => {
                    return Some(
                        self.handle_preview_failure(actor, "actor disconnected".to_owned()),
                    );
                }
            }
        }
        if let Some(mut pending) = self.save_rx.take() {
            match pending.rx.try_recv() {
                Ok(Some(Ok(report))) => {
                    self.saved = pending.model.clone();
                    self.last_generation = Some(report.outcome.generation);
                    self.last_saved_path = Some(pending.path.clone());
                    let _ = self.drive(actor);
                    return Some(SessionEvent::SaveSucceeded {
                        generation: report.outcome.generation,
                    });
                }
                Ok(Some(Err(error))) => {
                    let _ = self.drive(actor);
                    return Some(SessionEvent::SaveFailed(error.to_string()));
                }
                Ok(None) => self.save_rx = Some(pending),
                Err(_) => {
                    let _ = self.drive(actor);
                    return Some(SessionEvent::SaveFailed("actor disconnected".to_owned()));
                }
            }
        }
        if let Some(mut pending) = self.history_rx.take() {
            match pending.rx.try_recv() {
                Ok(Some(Ok(status))) => {
                    self.last_generation = Some(status.generation);
                    if status.applied && status.label == Some("Edit text") {
                        match pending.action {
                            HistoryAction::Undo => {
                                if let Some(previous) = self.undo_models.pop() {
                                    let old_confirmed = self.confirmed.clone();
                                    let merged = rebase_local_edits(
                                        &old_confirmed,
                                        &self.current,
                                        &previous,
                                    );
                                    self.redo_models.push(old_confirmed);
                                    self.confirmed = previous;
                                    self.current = merged;
                                }
                            }
                            HistoryAction::Redo => {
                                if let Some(next) = self.redo_models.pop() {
                                    let old_confirmed = self.confirmed.clone();
                                    let merged =
                                        rebase_local_edits(&old_confirmed, &self.current, &next);
                                    self.undo_models.push(old_confirmed);
                                    self.confirmed = next;
                                    self.current = merged;
                                }
                            }
                        }
                    }
                    return Some(SessionEvent::HistoryApplied(status));
                }
                Ok(Some(Err(error))) => {
                    return Some(SessionEvent::HistoryFailed(error.to_string()));
                }
                Ok(None) => self.history_rx = Some(pending),
                Err(_) => {
                    return Some(SessionEvent::HistoryFailed("actor disconnected".to_owned()));
                }
            }
        }
        self.drive(actor)
    }

    pub fn poll(&mut self, ctx: &egui::Context, actor: &PdfiumActor) -> Option<String> {
        let event = self.poll_event(actor)?;
        if matches!(
            event,
            SessionEvent::PreviewApplied
                | SessionEvent::HistoryApplied(_)
                | SessionEvent::SaveSucceeded { .. }
        ) {
            ctx.request_repaint();
        }
        Some(event.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use std::time::Duration;

    fn fixture() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf")
    }

    fn temp_pdf() -> PathBuf {
        let unique = format!(
            "arc-pdf-text-session-{}-{}.pdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let destination = std::env::temp_dir().join(unique);
        std::fs::copy(fixture(), &destination).expect("copy fixture");
        destination
    }

    fn open_actor(path: &Path) -> PdfiumActor {
        let actor = PdfiumActor::spawn_thread();
        block_on(actor.open(path))
            .expect("open reply")
            .expect("document info");
        actor
    }

    fn wait_started(session: &mut TextEditSession, ctx: &egui::Context, actor: &PdfiumActor) {
        for _ in 0..2000 {
            let _ = session.poll(ctx, actor);
            if session.session_id.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("text session did not start");
    }

    fn wait_message(
        session: &mut TextEditSession,
        ctx: &egui::Context,
        actor: &PdfiumActor,
        predicate: impl Fn(&str) -> bool,
    ) -> String {
        for _ in 0..5000 {
            if let Some(message) = session.poll(ctx, actor) {
                if predicate(&message) {
                    return message;
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("expected text session message did not arrive");
    }

    fn set_first_char(model: &mut TextModel, code: u32) {
        model.characters[0].char_code = code;
        model.characters[0].semantic_text = char::from_u32(code).expect("char").to_string();
    }

    fn text_code(actor: &PdfiumActor) -> u32 {
        block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model")
            .characters[0]
            .char_code
    }

    fn distinct_code(avoid: &[u32]) -> u32 {
        for code in [b'X' as u32, b'Y' as u32, b'Z' as u32, b'Q' as u32] {
            if !avoid.contains(&code) {
                return code;
            }
        }
        panic!("no distinct char code");
    }

    #[test]
    fn commit_and_end_flushes_unpreviewed_change() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        assert!(session.apply(TextFormatChange::FontSize(24.0)).is_ok());
        assert!(!session.commit_and_end(&actor));
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text session ended"
        });
        assert!(session.is_closed());

        let snapshot = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(
            snapshot.can_undo,
            "pending preview must be flushed to history"
        );
        assert!(snapshot.content_generation.0 > 0);
        assert!(block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));
    }

    #[test]
    fn cancel_discards_unpreviewed_change() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        assert!(session.apply(TextFormatChange::FontSize(24.0)).is_ok());
        assert!(session.cancel(&actor));
        assert!(session.is_closed());

        let snapshot = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(!snapshot.can_undo);
        assert_eq!(snapshot.content_generation.0, 0);
        assert!(!block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));
    }

    #[test]
    fn cancel_keeps_already_previewed_change_and_drops_later_local_edit() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let replacement = if original == b'X' as u32 {
            b'Y' as u32
        } else {
            b'X' as u32
        };
        let dropped = if replacement == b'Z' as u32 {
            b'Q' as u32
        } else {
            b'Z' as u32
        };
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, replacement);
        session.preview(&actor);
        let snapshot = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(snapshot.can_undo);

        set_first_char(&mut session.current, dropped);
        assert!(session.cancel(&actor));
        assert!(session.is_closed());

        assert_eq!(text_code(&actor), replacement);
    }

    #[test]
    fn preview_is_not_confirmed_before_actor_reply() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let replacement = distinct_code(&[original]);
        let mut session = TextEditSession::new(model.clone(), 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, replacement);
        session.preview(&actor);
        assert_eq!(session.confirmed, model);
        assert_eq!(session.current.characters[0].char_code, replacement);

        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed, session.current);
        assert_eq!(text_code(&actor), replacement);
    }

    #[test]
    fn preview_failure_does_not_confirm_and_save_retries_after_fix() {
        let destination = temp_pdf();
        let original_bytes = std::fs::read(&destination).expect("read fixture copy");
        let actor = open_actor(&destination);
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let replacement = distinct_code(&[original]);
        let mut session = TextEditSession::new(model.clone(), 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        session.current.objects[0].char_end = session.current.characters.len() + 1;
        session.preview(&actor);
        let failure = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("Text preview failed")
        });
        assert!(failure.contains("order isomorphism"), "failure={failure}");
        assert_eq!(session.confirmed, model);
        let snapshot = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(!snapshot.can_undo);
        assert_eq!(snapshot.content_generation.0, 0);
        assert!(!block_on(actor.is_dirty())
            .expect("dirty reply")
            .expect("dirty"));

        assert!(session.save(&actor, &destination));
        let save_failure = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("Save failed")
        });
        assert!(save_failure.contains("text preview failed"));
        assert_eq!(
            std::fs::read(&destination).expect("read after failed save"),
            original_bytes,
            "failed preview must not write the file"
        );
        assert_eq!(session.confirmed, model);

        session.current = model.clone();
        set_first_char(&mut session.current, replacement);
        session.preview(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed, session.current);
        assert_eq!(text_code(&actor), replacement);
        assert!(session.save(&actor, &destination));
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Saved document"
        });
        assert!(session.commit_and_end(&actor));

        let reopened = open_actor(&destination);
        assert_eq!(text_code(&reopened), replacement);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&destination);
    }

    #[test]
    fn save_request_is_bound_to_state_at_send_and_keeps_newer_edits() {
        let destination = temp_pdf();
        let actor = open_actor(&destination);
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let first = distinct_code(&[original]);
        let second = distinct_code(&[original, first]);
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, first);
        session.preview(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        let saved_model = session.current.clone();

        assert!(session.save(&actor, &destination));
        set_first_char(&mut session.current, second);
        session.preview(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Saved document"
        });
        assert_eq!(session.current.characters[0].char_code, second);
        assert_eq!(session.confirmed, saved_model);
        assert_eq!(session.saved, saved_model);

        let first_check = open_actor(&destination);
        assert_eq!(text_code(&first_check), first);
        drop(first_check);

        assert!(session.save(&actor, &destination));
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Saved document"
        });
        let second_check = open_actor(&destination);
        assert_eq!(text_code(&second_check), second);
        drop(second_check);
        drop(actor);
        let _ = std::fs::remove_file(&destination);
    }

    #[test]
    fn consecutive_text_previews_undo_and_redo_restore_each_state() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let first = distinct_code(&[original]);
        let second = distinct_code(&[original, first]);
        let third = distinct_code(&[original, first, second]);
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        for code in [first, second, third] {
            set_first_char(&mut session.current, code);
            session.preview(&actor);
            wait_message(&mut session, &ctx, &actor, |message| {
                message == "Text preview updated"
            });
            assert_eq!(text_code(&actor), code);
            assert_eq!(session.confirmed.characters[0].char_code, code);
        }

        for code in [second, first, original] {
            session.undo(&actor);
            let message = wait_message(&mut session, &ctx, &actor, |message| {
                message.starts_with("History ")
            });
            assert!(message.contains("applied=true"), "message={message}");
            assert_eq!(text_code(&actor), code);
            assert_eq!(session.current.characters[0].char_code, code);
            assert_eq!(session.confirmed.characters[0].char_code, code);
        }
        session.undo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=false"), "message={message}");
        assert_eq!(text_code(&actor), original);

        for code in [first, second, third] {
            session.redo(&actor);
            let message = wait_message(&mut session, &ctx, &actor, |message| {
                message.starts_with("History ")
            });
            assert!(message.contains("applied=true"), "message={message}");
            assert_eq!(text_code(&actor), code);
            assert_eq!(session.current.characters[0].char_code, code);
            assert_eq!(session.confirmed.characters[0].char_code, code);
        }
        session.redo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=false"), "message={message}");
        assert_eq!(text_code(&actor), third);
    }

    fn set_model_font_name(model: &mut TextModel, object_index: usize, name: &str) {
        for object in &mut model.objects {
            if object.object_index == object_index {
                object.font_name = name.to_owned();
            }
        }
        for character in &mut model.characters {
            if character.object_index == object_index {
                character.font_name = name.to_owned();
            }
        }
    }

    fn set_model_font_size(model: &mut TextModel, object_index: usize, size: f32) {
        for object in &mut model.objects {
            if object.object_index == object_index {
                object.font_size = size;
            }
        }
        for character in &mut model.characters {
            if character.object_index == object_index {
                character.font_size = size;
            }
        }
    }

    #[test]
    fn queued_undo_redo_are_serialized_after_previous_history_reply() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let first = distinct_code(&[original]);
        let second = distinct_code(&[original, first]);
        let third = distinct_code(&[original, first, second]);
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        for code in [first, second, third] {
            set_first_char(&mut session.current, code);
            session.preview(&actor);
            wait_message(&mut session, &ctx, &actor, |message| {
                message == "Text preview updated"
            });
        }

        session.undo(&actor);
        session.undo(&actor);
        session.undo(&actor);
        for code in [second, first, original] {
            let message = wait_message(&mut session, &ctx, &actor, |message| {
                message.starts_with("History ")
            });
            assert!(message.contains("applied=true"), "message={message}");
            assert_eq!(text_code(&actor), code);
            assert_eq!(session.confirmed.characters[0].char_code, code);
        }

        session.redo(&actor);
        session.redo(&actor);
        session.redo(&actor);
        for code in [first, second, third] {
            let message = wait_message(&mut session, &ctx, &actor, |message| {
                message.starts_with("History ")
            });
            assert!(message.contains("applied=true"), "message={message}");
            assert_eq!(text_code(&actor), code);
            assert_eq!(session.confirmed.characters[0].char_code, code);
        }
    }

    #[test]
    fn edit_after_undo_is_preserved_and_uses_undone_baseline() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let first = distinct_code(&[original]);
        let second = distinct_code(&[original, first]);
        let after_undo = distinct_code(&[original, first, second]);
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        for code in [first, second] {
            set_first_char(&mut session.current, code);
            session.preview(&actor);
            wait_message(&mut session, &ctx, &actor, |message| {
                message == "Text preview updated"
            });
        }

        session.undo(&actor);
        set_first_char(&mut session.current, after_undo);
        session.preview(&actor);
        assert!(
            session.preview.is_none(),
            "preview must wait for the in-flight undo reply"
        );
        assert_eq!(session.confirmed.characters[0].char_code, second);

        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(session.confirmed.characters[0].char_code, first);
        assert_eq!(session.current.characters[0].char_code, after_undo);

        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed.characters[0].char_code, after_undo);
        assert_eq!(text_code(&actor), after_undo);

        session.undo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(text_code(&actor), first);
        session.undo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(text_code(&actor), original);
        session.redo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(text_code(&actor), first);
        session.redo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(text_code(&actor), after_undo);
    }

    #[test]
    fn undo_font_size_then_immediate_font_name_edit_keeps_both() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original_size = model.objects[0].font_size;
        let target_size = if (original_size - 24.0).abs() < 0.01 {
            30.0
        } else {
            24.0
        };
        let new_name = "UndoTestFontName";
        let mut session = TextEditSession::new(model.clone(), 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        assert!(session
            .apply(TextFormatChange::FontSize(target_size))
            .is_ok());
        session.preview(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed.objects[0].font_size, target_size);

        session.undo(&actor);
        assert!(session
            .apply(TextFormatChange::FontName(new_name.to_owned()))
            .is_ok());
        session.preview(&actor);
        assert!(session.preview.is_none());
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(session.confirmed.objects[0].font_size, original_size);
        assert_eq!(session.current.objects[0].font_size, original_size);
        assert_eq!(session.current.objects[0].font_name, new_name);

        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        let mut expected = model.clone();
        set_model_font_name(&mut expected, 0, new_name);
        assert_eq!(session.current, expected);
        assert_eq!(session.confirmed, expected);

        session.undo(&actor);
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(session.current, model);
        assert_eq!(session.confirmed, model);
    }

    #[test]
    fn undo_font_name_then_immediate_font_size_edit_keeps_both() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original_name = model.objects[0].font_name.clone();
        let original_size = model.objects[0].font_size;
        let target_size = if (original_size - 24.0).abs() < 0.01 {
            30.0
        } else {
            24.0
        };
        let changed_name = "UndoTempFontName";
        let mut session = TextEditSession::new(model.clone(), 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        assert!(session
            .apply(TextFormatChange::FontName(changed_name.to_owned()))
            .is_ok());
        session.preview(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed.objects[0].font_name, changed_name);

        session.undo(&actor);
        assert!(session
            .apply(TextFormatChange::FontSize(target_size))
            .is_ok());
        session.preview(&actor);
        assert!(session.preview.is_none());
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert!(message.contains("applied=true"), "message={message}");
        assert_eq!(session.confirmed.objects[0].font_name, original_name);
        assert_eq!(session.current.objects[0].font_name, original_name);
        assert_eq!(session.current.objects[0].font_size, target_size);

        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        let mut expected = model.clone();
        set_model_font_size(&mut expected, 0, target_size);
        assert_eq!(session.current, expected);
        assert_eq!(session.confirmed, expected);
    }

    #[test]
    fn preview_requests_are_serialized_and_confirm_in_order() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let first = distinct_code(&[original]);
        let second = distinct_code(&[original, first]);
        let mut session = TextEditSession::new(model.clone(), 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, first);
        session.preview(&actor);
        set_first_char(&mut session.current, second);
        session.preview(&actor);
        assert_eq!(session.confirmed, model);

        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed.characters[0].char_code, first);
        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Text preview updated"
        });
        assert_eq!(session.confirmed.characters[0].char_code, second);
        assert_eq!(session.undo_models.len(), 2);

        session.undo(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert_eq!(text_code(&actor), first);
        session.undo(&actor);
        wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("History ")
        });
        assert_eq!(text_code(&actor), original);
    }

    #[test]
    fn cancel_waits_for_inflight_preview_confirmation() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let replacement = distinct_code(&[original]);
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, replacement);
        session.preview(&actor);
        if !session.cancel(&actor) {
            for _ in 0..2000 {
                let _ = session.poll(&ctx, &actor);
                if session.is_closed() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(session.is_closed());
        assert_eq!(text_code(&actor), replacement);
    }

    #[test]
    fn commit_failure_reports_error_and_leaves_document_unchanged() {
        let actor = open_actor(&fixture());
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let replacement = distinct_code(&[original]);
        let mut session = TextEditSession::new(model.clone(), 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, replacement);
        session.current.objects[0].char_end = session.current.characters.len() + 1;
        assert!(!session.commit_and_end(&actor));
        let message = wait_message(&mut session, &ctx, &actor, |message| {
            message.starts_with("Text commit failed")
        });
        assert!(message.contains("order isomorphism"), "message={message}");
        assert!(!session.is_closed());
        assert!(session.has_local_changes());
        assert_eq!(session.confirmed, model);
        assert_eq!(text_code(&actor), original);
        let snapshot = block_on(actor.edit_snapshot())
            .expect("snapshot reply")
            .expect("snapshot");
        assert!(!snapshot.can_undo);
        assert_eq!(snapshot.content_generation.0, 0);
    }

    #[test]
    fn save_flushes_pending_preview_before_writing_file() {
        let destination = temp_pdf();
        let actor = open_actor(&destination);
        let model = block_on(actor.extract_text(PageId(0)))
            .expect("extract reply")
            .expect("text model");
        let original = model.characters[0].char_code;
        let replacement = distinct_code(&[original]);
        let mut session = TextEditSession::new(model, 0);
        session.begin(&actor);
        let ctx = egui::Context::default();
        wait_started(&mut session, &ctx, &actor);

        set_first_char(&mut session.current, replacement);
        session.save(&actor, &destination);

        wait_message(&mut session, &ctx, &actor, |message| {
            message == "Saved document"
        });
        assert!(session.commit_and_end(&actor));

        let reopened = open_actor(&destination);
        assert_eq!(text_code(&reopened), replacement);
        drop(actor);
        drop(reopened);
        let _ = std::fs::remove_file(&destination);
    }

    #[test]
    fn ending_while_begin_is_in_flight_closes_after_reply() {
        let actor = open_actor(&fixture());
        let ctx = egui::Context::default();
        let (tx, rx) = futures::channel::oneshot::channel::<Result<u64, ActorError>>();
        let mut session = TextEditSession::new(TextModel::new(PageId(0)), 0);
        session.begin_rx = Some(rx);
        assert!(!session.commit_and_end(&actor));
        assert!(session.is_ending());
        assert!(!session.is_closed());
        tx.send(Ok(42)).expect("send session id");
        let status = session.poll(&ctx, &actor);
        assert!(status.is_some());
        assert!(session.is_closed());
        assert!(!session.is_ending());

        let (tx, rx) = futures::channel::oneshot::channel::<Result<u64, ActorError>>();
        let mut session = TextEditSession::new(TextModel::new(PageId(0)), 0);
        session.begin_rx = Some(rx);
        tx.send(Ok(7)).expect("send session id");
        assert!(session.cancel(&actor));
        assert!(session.is_closed());
        assert!(!session.is_ending());
    }
}
