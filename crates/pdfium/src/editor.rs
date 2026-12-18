//! Editor facade over a PDFium `Document`.
//!
//! `DocumentEditor` owns the per-document dirty flags, generation counter,
//! undo history and active sessions. It is deliberately `!Send`: all engine
//! operations run on the actor/serial thread. Undo registration is available
//! only through `register_undo` on the UI/model side.

use super::{
    save, undo::Command, CommitGate, CommitPayload, Document, EngineError, PdfSession, Result,
    UndoStack,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Dirty channels mirror ArcPDFKit's two persistence paths.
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

/// One active session slot with its one-shot commit fence and dirty marker.
struct ActiveSession {
    gate: CommitGate,
    dirty: bool,
}

/// Send-safe save result for actor replies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveOutcome {
    pub dirty_before: DirtyState,
    pub committed_sessions: usize,
    pub generation: u64,
}

/// One erased session handed to the single save entry.
pub struct PendingSession {
    pub id: u64,
    pub session: Box<dyn PdfSession<Data = CommitPayload>>,
    pub undo: Box<dyn Command>,
    pub redo: Box<dyn Command>,
}

/// The single write entry for a document.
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

    /// Current content generation as the value type shared with render guards.
    pub fn content_generation(&self) -> arc_pdf_model::ContentGeneration {
        arc_pdf_model::ContentGeneration(self.generation)
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    fn advance_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Mark an annotation-channel change. Memory state is already consistent
    /// when this returns; persistence happens at the next save.
    ///
    /// Annotations live in their own layer. This must NOT advance the content
    /// generation: doing so would invalidate every preview/tile and re-render
    /// the page when a highlight is added (§5.6/§5.7).
    pub fn mark_annotation_dirty(&mut self, page: u32) {
        self.dirty.annotations = true;
        if !self.dirty_pages.contains(&page) {
            self.dirty_pages.push(page);
        }
    }

    /// Mark a page-object/content-stream change; the page's content stream is
    /// regenerated before the next save.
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

    /// UI/model side only. The executor segment of a save must not call this.
    pub fn register_undo(&mut self, undo: Box<dyn Command>, redo: Box<dyn Command>) {
        self.history.register(undo, redo);
    }

    /// Run an undo command with the current document installed on this
    /// executor. Returns with a consistent memory state and marks the document
    /// dirty so a later save persists the replayed state.
    pub fn undo(&mut self) -> Result<()> {
        let result = super::with_current_document(&self.document, || self.history.undo());
        if result.is_ok() {
            self.after_history_replay();
        }
        result
    }

    pub fn redo(&mut self) -> Result<()> {
        let result = super::with_current_document(&self.document, || self.history.redo());
        if result.is_ok() {
            self.after_history_replay();
        }
        result
    }

    /// Text replays already regenerated the page content; bump the content
    /// generation so cached tiles drop and the region repaints. Annotation
    /// replays keep the cheap annotation-dirty path (§5.6/§5.7).
    fn after_history_replay(&mut self) {
        if self.history.last_content_touched() {
            self.dirty.content_streams = true;
            self.advance_generation();
        } else {
            self.mark_annotation_dirty(0);
        }
    }

    /// Add an active session slot. Empty sessions are ignored by the save
    /// commit pass, matching the `isEmpty` contract.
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

    /// Commit one typed session through the four-phase protocol. Undo is
    /// registered here by the model side, after `perform_commit` returns.
    pub fn commit_session<S>(
        &mut self,
        id: u64,
        session: &S,
        undo: Box<dyn Command>,
        redo: Box<dyn Command>,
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
            self.register_undo(undo, redo);
            self.mark_annotation_dirty(0);
        }
        Ok(committed)
    }

    /// The single write entry: commit all active sessions, flush dirty
    /// content streams, then atomically save. Undo commands are supplied by
    /// the UI/model side and registered only after the engine segment.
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
            self.history.register(pending.undo, pending.redo);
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
            self.mark_annotation_dirty(0);
        }
        Ok(did_commit)
    }

    /// Remove a session slot without committing. Used by cancel/ESC and by
    /// empty-session cleanup during a tool switch.
    pub fn end_session(&mut self, id: u64) {
        self.sessions.remove(&id);
    }

    /// Cleanup phase for a session after commit.
    pub fn cleanup_session<S: PdfSession>(&mut self, id: u64, session: &mut S) {
        if let Some(active) = self.sessions.get_mut(&id) {
            if active.gate.is_committed() {
                session.cleanup();
                active.dirty = false;
            }
        }
    }

    /// Regenerate content streams for dirty pages before writing bytes.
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

    #[test]
    fn dirty_flags_and_generation_track_changes() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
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
