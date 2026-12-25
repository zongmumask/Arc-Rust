use super::{
    impact::{AffectedPages, EditImpact, Scope},
    save, undo::Command, CommitGate, CommitPayload, Document, EngineError, PdfSession, Result,
    UndoStack,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirtyState {
    pub annotations: bool,
    pub content_streams: bool,
    pub document_structure: bool,
}

impl DirtyState {
    pub fn any(&self) -> bool {
        self.annotations || self.content_streams || self.document_structure
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

struct ActiveSession {
    gate: CommitGate,
    dirty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveOutcome {
    pub dirty_before: DirtyState,
    pub committed_sessions: usize,
    pub generation: u64,
}

pub struct PendingSession {
    pub id: u64,
    pub session: Box<dyn PdfSession<Data = CommitPayload>>,
    pub undo: Box<dyn Command>,
    pub redo: Box<dyn Command>,
    pub impact: EditImpact,
}

pub struct DocumentEditor {
    document: Document,
    generation: u64,
    dirty: DirtyState,
    dirty_pages: Vec<u32>,
    history: UndoStack,
    sessions: HashMap<u64, ActiveSession>,
    next_session_id: u64,
    save_path: Option<PathBuf>,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl DocumentEditor {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            generation: 0,
            dirty: DirtyState::default(),
            dirty_pages: Vec::new(),
            history: UndoStack::default(),
            sessions: HashMap::new(),
            next_session_id: 1,
            save_path: None,
            _not_send: std::marker::PhantomData,
        }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn dirty(&self) -> DirtyState {
        self.dirty
    }

    pub fn save_path(&self) -> Option<&Path> {
        self.save_path.as_deref()
    }

    pub fn content_generation(&self) -> arc_pdf_model::ContentGeneration {
        arc_pdf_model::ContentGeneration(self.generation)
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.history.undo_label()
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.history.redo_label()
    }

    fn advance_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn mark_annotation_dirty(&mut self, page: u32) {
        self.dirty.annotations = true;
        if !self.dirty_pages.contains(&page) {
            self.dirty_pages.push(page);
        }
    }

    pub fn mark_content_dirty(&mut self, page: u32) {
        self.dirty.content_streams = true;
        if !self.dirty_pages.contains(&page) {
            self.dirty_pages.push(page);
        }
        self.advance_generation();
    }

    pub fn mark_structure_dirty(&mut self) {
        self.dirty.document_structure = true;
        self.advance_generation();
    }

    pub fn mark_form_dirty(&mut self, page: u32) {
        self.dirty.annotations = true;
        if !self.dirty_pages.contains(&page) {
            self.dirty_pages.push(page);
        }
    }

    pub fn apply_impact(&mut self, impact: &EditImpact) {
        let pages: Vec<u32> = match impact.affected_pages() {
            AffectedPages::Pages(pages) => pages.iter().map(|page| page.0).collect(),
            AffectedPages::All => (0..self.document.page_count() as u32).collect(),
        };
        match impact.scope() {
            Scope::Full => {
                self.dirty.annotations = true;
                self.dirty.content_streams = true;
                self.dirty.document_structure = true;
                if let AffectedPages::Pages(pages) = impact.affected_pages() {
                    for page in pages {
                        if !self.dirty_pages.contains(&page.0) {
                            self.dirty_pages.push(page.0);
                        }
                    }
                }
                self.advance_generation();
            }
            Scope::Content => {
                self.dirty.content_streams = true;
                for page in pages {
                    if !self.dirty_pages.contains(&page) {
                        self.dirty_pages.push(page);
                    }
                }
                self.advance_generation();
            }
            Scope::Comments | Scope::Form | Scope::Links => {
                self.dirty.annotations = true;
                for page in pages {
                    if !self.dirty_pages.contains(&page) {
                        self.dirty_pages.push(page);
                    }
                }
            }
            Scope::Metadata => {
                self.dirty.document_structure = true;
                if let AffectedPages::Pages(pages) = impact.affected_pages() {
                    for page in pages {
                        if !self.dirty_pages.contains(&page.0) {
                            self.dirty_pages.push(page.0);
                        }
                    }
                }
                self.advance_generation();
            }
        }
    }

    pub fn register_undo(
        &mut self,
        undo: Box<dyn Command>,
        redo: Box<dyn Command>,
        impact: EditImpact,
    ) {
        self.history.register(undo, redo, impact);
    }

    pub fn undo(&mut self) -> Result<Option<EditImpact>> {
        if !self.history.can_undo() {
            return Ok(None);
        }
        let impact = super::with_current_document(&self.document, || self.history.undo())?;
        if let Some(impact) = &impact {
            self.after_history_replay(impact);
        }
        Ok(impact)
    }

    pub fn redo(&mut self) -> Result<Option<EditImpact>> {
        if !self.history.can_redo() {
            return Ok(None);
        }
        let impact = super::with_current_document(&self.document, || self.history.redo())?;
        if let Some(impact) = &impact {
            self.after_history_replay(impact);
        }
        Ok(impact)
    }

    fn after_history_replay(&mut self, impact: &EditImpact) {
        self.apply_impact(impact);
    }

    pub fn add_session(&mut self, dirty: bool) -> u64 {
        let id = self.next_session_id;
        self.next_session_id = self.next_session_id.wrapping_add(1);
        self.sessions.insert(
            id,
            ActiveSession {
                gate: CommitGate::default(),
                dirty,
            },
        );
        id
    }

    fn session_dirty(&self, id: u64) -> Result<bool> {
        let Some(active) = self.sessions.get(&id) else {
            return Err(EngineError::new(format!("unknown session id {id}")));
        };
        Ok(active.dirty)
    }

    fn session_gate(&mut self, id: u64) -> Result<&mut CommitGate> {
        let Some(active) = self.sessions.get_mut(&id) else {
            return Err(EngineError::new(format!("unknown session id {id}")));
        };
        Ok(&mut active.gate)
    }

    pub fn commit_session<S>(
        &mut self,
        id: u64,
        session: &S,
        undo: Box<dyn Command>,
        redo: Box<dyn Command>,
        impact: EditImpact,
    ) -> Result<bool>
    where
        S: PdfSession,
    {
        if !self.session_dirty(id)? {
            return Ok(false);
        }
        // Take history temporarily so the fence cannot touch undo state while
        // the engine-side `perform_commit` runs.
        let mut history = std::mem::take(&mut self.history);
        let document = &self.document as *const Document;
        // SAFETY: `with_current_document` synchronously scopes the raw pointer
        // to this call; no command or snapshot retains it afterwards.
        let committed = super::with_current_document(unsafe { &*document }, || {
            self.session_gate(id)
                .expect("session was checked above")
                .commit_with(session, &mut history)
        })?;
        self.history = history;
        if committed {
            self.register_undo(undo, redo, impact.clone());
            self.apply_impact(&impact);
        }
        Ok(committed)
    }

    pub fn commit_sessions_then_save(
        &mut self,
        destination: &Path,
        sessions: Vec<PendingSession>,
    ) -> Result<SaveOutcome> {
        let dirty_before = self.dirty;
        let mut committed = 0usize;
        let mut committed_sessions = Vec::new();
        for pending in sessions {
            let did_commit = self.commit_erased(&pending)?;
            if did_commit {
                committed += 1;
                committed_sessions.push(pending);
            }
        }
        self.flush_dirty_content()?;
        // A save failure keeps memory state and dirty flags; undo is not
        // registered for a write that never happened.
        save::save_document(&self.document, destination)?;
        for pending in committed_sessions {
            self.history
                .register(pending.undo, pending.redo, pending.impact);
            if let Some(active) = self.sessions.get_mut(&pending.id) {
                active.dirty = false;
            }
        }
        self.dirty.clear();
        self.dirty_pages.clear();
        self.save_path = Some(destination.to_path_buf());
        Ok(SaveOutcome {
            dirty_before,
            committed_sessions: committed,
            generation: self.generation,
        })
    }

    fn commit_erased(&mut self, pending: &PendingSession) -> Result<bool> {
        if !self.session_dirty(pending.id)? {
            return Ok(false);
        }
        // A scratch history keeps the four-phase protocol intact without
        // mutating the document history during the engine segment.
        let mut scratch = UndoStack::default();
        let document = &self.document as *const Document;
        // SAFETY: the pointer is scoped to this synchronous call.
        let did_commit = super::with_current_document(unsafe { &*document }, || {
            self.session_gate(pending.id)
                .expect("session was checked above")
                .commit_with(pending.session.as_ref(), &mut scratch)
        })?;
        if did_commit {
            self.apply_impact(&pending.impact);
        }
        Ok(did_commit)
    }

    pub fn end_session(&mut self, id: u64) {
        self.sessions.remove(&id);
    }

    pub fn cleanup_session<S: PdfSession>(&mut self, id: u64, session: &mut S) {
        if let Some(active) = self.sessions.get_mut(&id) {
            if active.gate.is_committed() {
                session.cleanup();
                active.dirty = false;
            }
        }
    }

    pub fn flush_dirty_content(&mut self) -> Result<()> {
        if !self.dirty.content_streams {
            return Ok(());
        }
        let pages = std::mem::take(&mut self.dirty_pages);
        for page in &pages {
            save::generate_content(&self.document, arc_pdf_model::PageId(*page))?;
        }
        self.dirty_pages = pages;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct NoopCommand;

    impl Command for NoopCommand {
        fn label(&self) -> &'static str {
            "noop"
        }

        fn execute(&self) -> Result<Box<dyn Command>> {
            Ok(Box::new(NoopCommand))
        }
    }

    #[derive(Debug)]
    struct FailingCommand;

    impl Command for FailingCommand {
        fn label(&self) -> &'static str {
            "failing"
        }

        fn execute(&self) -> Result<Box<dyn Command>> {
            Err(EngineError::new("command failed"))
        }
    }

    fn open_editor() -> DocumentEditor {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        DocumentEditor::new(doc)
    }

    #[test]
    fn empty_history_undo_and_redo_do_not_advance_generation() {
        let mut editor = open_editor();
        assert_eq!(editor.generation(), 0);
        editor.undo().expect("empty undo");
        editor.redo().expect("empty redo");
        assert_eq!(editor.generation(), 0);
        assert!(!editor.can_undo());
        assert!(!editor.can_redo());
        assert!(!editor.dirty().any());
    }

    #[test]
    fn failed_undo_keeps_history_and_generation() {
        let mut editor = open_editor();
        editor.register_undo(
            Box::new(FailingCommand),
            Box::new(FailingCommand),
            EditImpact::full(),
        );
        assert!(editor.undo().is_err());
        assert!(editor.can_undo());
        assert!(!editor.can_redo());
        assert_eq!(editor.generation(), 0);
        assert!(!editor.dirty().any());
    }

    #[test]
    fn consecutive_undo_and_redo_advance_generation() {
        let mut editor = open_editor();
        let impact = EditImpact::page(Scope::Content, arc_pdf_model::PageId(0));
        editor.register_undo(Box::new(NoopCommand), Box::new(NoopCommand), impact);
        let undone = editor.undo().expect("undo").expect("impact");
        assert_eq!(undone.scope(), Scope::Content);
        assert_eq!(editor.generation(), 1);
        assert!(!editor.can_undo());
        assert!(editor.can_redo());
        editor.redo().expect("redo").expect("impact");
        assert_eq!(editor.generation(), 2);
        assert!(editor.can_undo());
        assert!(!editor.can_redo());
    }

    #[test]
    fn history_replay_applies_entry_impact_instead_of_binary_content_flag() {
        let mut editor = open_editor();
        let comments = EditImpact::page(Scope::Comments, arc_pdf_model::PageId(1));
        editor.register_undo(Box::new(NoopCommand), Box::new(NoopCommand), comments);
        editor.undo().expect("undo comments").expect("impact");
        assert!(editor.dirty().annotations);
        assert!(!editor.dirty().content_streams);
        assert!(!editor.dirty().document_structure);
        assert_eq!(editor.generation(), 0);
        assert!(editor.dirty_pages.contains(&1));
        editor.redo().expect("redo comments").expect("impact");
        assert_eq!(editor.generation(), 0);

        let form = EditImpact::page(Scope::Form, arc_pdf_model::PageId(0));
        editor.register_undo(Box::new(NoopCommand), Box::new(NoopCommand), form);
        editor.undo().expect("undo form").expect("impact");
        assert!(editor.dirty().annotations);
        assert_eq!(editor.generation(), 0);

        let content = EditImpact::page(Scope::Content, arc_pdf_model::PageId(2));
        editor.register_undo(Box::new(NoopCommand), Box::new(NoopCommand), content);
        editor.undo().expect("undo content").expect("impact");
        assert!(editor.dirty().content_streams);
        assert_eq!(editor.generation(), 1);
        assert!(editor.dirty_pages.contains(&2));

        let structure = EditImpact::full();
        editor.register_undo(Box::new(NoopCommand), Box::new(NoopCommand), structure);
        editor.undo().expect("undo structure").expect("impact");
        assert!(editor.dirty().annotations);
        assert!(editor.dirty().content_streams);
        assert!(editor.dirty().document_structure);
        assert_eq!(editor.generation(), 2);
    }

    #[test]
    fn form_dirty_does_not_advance_generation() {
        let mut editor = open_editor();
        editor.mark_form_dirty(0);
        assert!(editor.dirty().annotations);
        assert!(!editor.dirty().content_streams);
        assert_eq!(editor.generation(), 0);
        assert!(editor.dirty_pages.contains(&0));
    }

    #[test]
    fn dirty_flags_and_generation_track_changes() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let mut editor = DocumentEditor::new(doc);
        assert!(!editor.dirty().any());
        assert_eq!(editor.generation(), 0);
        editor.mark_annotation_dirty(0);
        assert!(editor.dirty().annotations);
        // Annotation-only changes must not invalidate page pixels.
        assert_eq!(editor.generation(), 0);
        editor.mark_content_dirty(3);
        assert!(editor.dirty().content_streams);
        assert_eq!(editor.generation(), 1);
    }
}
