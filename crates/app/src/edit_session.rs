//! Text edit session bridge for egui: owns before/after `TextModel` snapshots
//! and drives the worker's preview / commit / save protocol.

use arc_pdf_model::{PageId, TextModel};
use arc_pdf_worker::{
    ActorError, EditCommand, EditSnapshot, PdfiumActor, SaveReport, TextEdit, UndoStatus,
};
use futures::channel::oneshot;

#[derive(Clone, Debug)]
pub enum TextFormatChange {
    FontName(String),
    FontSize(f32),
}

pub struct TextEditSession {
    before: TextModel,
    current: TextModel,
    object_index: usize,
    session_id: Option<u64>,
    begin_rx: Option<oneshot::Receiver<Result<u64, ActorError>>>,
    preview_rx: Option<oneshot::Receiver<Result<EditSnapshot, ActorError>>>,
    save_rx: Option<oneshot::Receiver<Result<SaveReport, ActorError>>>,
    history_rx: Option<oneshot::Receiver<Result<UndoStatus, ActorError>>>,
    pub last_generation: Option<u64>,
}

impl TextEditSession {
    pub fn new(model: TextModel, object_index: usize) -> Self {
        Self {
            before: model.clone(),
            current: model,
            object_index,
            session_id: None,
            begin_rx: None,
            preview_rx: None,
            save_rx: None,
            history_rx: None,
            last_generation: None,
        }
    }

    pub fn page(&self) -> PageId {
        self.before.page
    }

    pub fn is_dirty(&self) -> bool {
        self.current.semantic_string() != self.before.semantic_string()
            || self.current.characters != self.before.characters
    }

    pub fn begin(&mut self, actor: &PdfiumActor) {
        let command = EditCommand::EditText(Box::new(TextEdit {
            before: self.before.clone(),
            after: self.current.clone(),
        }));
        self.begin_rx = Some(actor.begin_session(command));
    }

    pub fn apply(&mut self, change: TextFormatChange) -> bool {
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
            return false;
        }
        self.current = next;
        true
    }

    pub fn preview(&mut self, actor: &PdfiumActor) {
        self.preview_rx = Some(actor.preview_text(
            self.page(),
            self.before.clone(),
            self.current.clone(),
        ));
    }

    pub fn save(&mut self, actor: &PdfiumActor, path: &std::path::Path) {
        let sessions = self
            .session_id
            .map(|id| {
                vec![(
                    id,
                    EditCommand::EditText(Box::new(TextEdit {
                        before: self.before.clone(),
                        after: self.current.clone(),
                    })),
                )]
            })
            .unwrap_or_default();
        if let Some(id) = self.session_id {
            let command = EditCommand::EditText(Box::new(TextEdit {
                before: self.before.clone(),
                after: self.current.clone(),
            }));
            let _ = actor.commit_session(id, command);
        }
        self.save_rx = Some(actor.save(path, sessions));
    }

    pub fn undo(&mut self, actor: &PdfiumActor) {
        self.history_rx = Some(actor.undo());
    }

    pub fn redo(&mut self, actor: &PdfiumActor) {
        self.history_rx = Some(actor.redo());
    }

    pub fn end(&mut self, actor: &PdfiumActor) {
        if let Some(id) = self.session_id.take() {
            let _ = actor.end_session(id);
        }
    }

    /// Poll pending worker replies. Returns a status message when changed.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<String> {
        if let Some(mut rx) = self.begin_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(id))) => {
                    self.session_id = Some(id);
                    return Some("Text session started".to_owned());
                }
                Ok(Some(Err(error))) => return Some(format!("Text session failed: {error}")),
                Ok(None) => self.begin_rx = Some(rx),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.preview_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(snapshot))) => {
                    self.last_generation = Some(snapshot.generation);
                    ctx.request_repaint();
                    return Some("Text preview updated".to_owned());
                }
                Ok(Some(Err(error))) => return Some(format!("Text preview failed: {error}")),
                Ok(None) => self.preview_rx = Some(rx),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.save_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(report))) => {
                    self.before = self.current.clone();
                    let _ = report;
                    return Some("Saved document".to_owned());
                }
                Ok(Some(Err(error))) => return Some(format!("Save failed: {error}")),
                Ok(None) => self.save_rx = Some(rx),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.history_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(status))) => {
                    let UndoStatus { applied, can_undo, can_redo } = status;
                    return Some(format!(
                        "History applied={applied} can_undo={can_undo} can_redo={can_redo}"
                    ));
                }
                Ok(Some(Err(error))) => return Some(format!("History failed: {error}")),
                Ok(None) => self.history_rx = Some(rx),
                Err(_) => {}
            }
        }
        None
    }
}
