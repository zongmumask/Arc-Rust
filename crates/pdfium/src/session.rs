//! Two-phase commit protocol for L2 sessions.
//!
//! Mirrors `ArcPDFKit/Classes/Infrastructure/PDFSession.swift`: a session
//! captures UI-side data as an immutable snapshot, performs the engine-side
//! commit, registers its undo on the UI side, then cleans up. The fence makes
//! repeated `commit` calls a no-op (important for close-window double-commit).
//!
//! This module never touches PDFium handles: commands carry only send-safe
//! replay parameters, and the actual engine work is supplied by the host as
//! a closure executed on the actor/serial thread.

use super::undo::{Command, UndoStack};
use super::Result;

/// Opaque, immutable commit payload captured off the engine executor.
pub trait CommitData: std::any::Any + std::fmt::Debug + Send + Sync {}

impl<T> CommitData for T where T: std::any::Any + std::fmt::Debug + Send + Sync {}

/// A clonable, erased snapshot. `Arc` keeps capture immutable and makes the
/// payload usable from both concrete and trait-object sessions.
#[derive(Clone, Debug)]
pub struct CommitPayload(pub std::sync::Arc<dyn CommitData>);

impl CommitPayload {
    pub fn new<T: CommitData + 'static>(value: T) -> Self {
        Self(std::sync::Arc::new(value))
    }

    /// Borrow the erased snapshot as `Any` for typed downcasts at the
    /// executor boundary.
    pub fn as_any(&self) -> &dyn std::any::Any {
        self.0.as_ref()
    }
}

/// The four-phase session contract. `cleanup` takes `&mut self`, so the owner
/// calls it explicitly after `commit_with` returns; `commit_with` itself only
/// borrows the session immutably and cannot touch transient view state.
pub trait PdfSession: std::fmt::Debug {
    type Data: CommitData + Clone;

    fn is_empty(&self) -> bool;

    /// Phase 1: capture replay data as a value snapshot (UI/model side).
    fn capture_commit_data(&self) -> Option<Self::Data>;

    /// Phase 2: write to the engine only. Must not register undo.
    fn perform_commit(&self, data: Option<Self::Data>) -> Result<()>;

    /// Phase 3: register undo symmetrically (UI/model side only).
    fn register_commit_undo(&self, history: &mut UndoStack);

    /// Phase 4: release transient session resources.
    fn cleanup(&mut self);
}

/// One-shot fence shared by a session owner and its commit driver.
#[derive(Debug, Default)]
pub struct CommitGate {
    committed: bool,
}

impl CommitGate {
    pub fn is_committed(&self) -> bool {
        self.committed
    }

    /// Run phases 1–3 at most once per session. Returns `false` for an empty
    /// or already-committed session. The caller invokes `cleanup` afterwards
    /// (phase 4) on its owned session.
    pub fn commit_with<S>(&mut self, session: &S, history: &mut UndoStack) -> Result<bool>
    where
        S: PdfSession + ?Sized,
    {
        if self.committed || session.is_empty() {
            return Ok(false);
        }
        self.committed = true;
        let data = session.capture_commit_data();
        session.perform_commit(data)?;
        session.register_commit_undo(history);
        Ok(true)
    }
}

/// A ready-to-use session built from closures. `perform` captures engine
/// effects; `undo` and `redo` are commands built by the UI/model side.
pub struct DeferredSession<D, F, U, R>
where
    D: CommitData + Clone,
    F: Fn(Option<D>) -> Result<()>,
    U: Fn() -> Box<dyn Command>,
    R: Fn() -> Box<dyn Command>,
{
    data: Option<D>,
    empty: bool,
    perform: F,
    undo: U,
    redo: R,
}

impl<D, F, U, R> DeferredSession<D, F, U, R>
where
    D: CommitData + Clone,
    F: Fn(Option<D>) -> Result<()>,
    U: Fn() -> Box<dyn Command>,
    R: Fn() -> Box<dyn Command>,
{
    pub fn new(empty: bool, data: Option<D>, perform: F, undo: U, redo: R) -> Self {
        Self {
            data,
            empty,
            perform,
            undo,
            redo,
        }
    }
}

impl<D, F, U, R> std::fmt::Debug for DeferredSession<D, F, U, R>
where
    D: CommitData + Clone,
    F: Fn(Option<D>) -> Result<()>,
    U: Fn() -> Box<dyn Command>,
    R: Fn() -> Box<dyn Command>,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredSession")
            .field("data", &self.data)
            .field("empty", &self.empty)
            .finish_non_exhaustive()
    }
}

impl<D, F, U, R> PdfSession for DeferredSession<D, F, U, R>
where
    D: CommitData + Clone,
    F: Fn(Option<D>) -> Result<()>,
    U: Fn() -> Box<dyn Command>,
    R: Fn() -> Box<dyn Command>,
{
    type Data = D;

    fn is_empty(&self) -> bool {
        self.empty
    }

    fn capture_commit_data(&self) -> Option<Self::Data> {
        self.data.clone()
    }

    fn perform_commit(&self, data: Option<Self::Data>) -> Result<()> {
        (self.perform)(data)
    }

    fn register_commit_undo(&self, history: &mut UndoStack) {
        history.register((self.undo)(), (self.redo)());
    }

    fn cleanup(&mut self) {
        self.data = None;
        self.empty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::undo::UndoStack;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Debug, Clone)]
    struct Snapshot(u8);

    #[derive(Debug)]
    struct Flip {
        target: Arc<AtomicUsize>,
        value: usize,
    }

    impl Command for Flip {
        fn label(&self) -> &'static str {
            "flip"
        }
        fn execute(&self) -> Result<Box<dyn Command>> {
            self.target.store(self.value, Ordering::SeqCst);
            Ok(Box::new(Flip {
                target: self.target.clone(),
                value: 1 - self.value,
            }))
        }
    }

    #[test]
    fn commit_happens_at_most_once_and_cleanup_runs() {
        let engine = Arc::new(AtomicUsize::new(0));
        let model = Arc::new(AtomicUsize::new(0));
        let for_perform = engine.clone();
        let for_undo = model.clone();
        let for_redo = model.clone();
        let mut session = DeferredSession::new(
            false,
            Some(Snapshot(7)),
            move |data: Option<Snapshot>| {
                assert_eq!(data.expect("data").0, 7);
                for_perform.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            move || {
                Box::new(Flip {
                    target: for_undo.clone(),
                    value: 0,
                })
            },
            move || {
                Box::new(Flip {
                    target: for_redo.clone(),
                    value: 1,
                })
            },
        );

        let mut gate = CommitGate::default();
        let mut history = UndoStack::default();
        assert!(gate
            .commit_with(&session, &mut history)
            .expect("first commit"));
        session.cleanup();
        assert!(session.is_empty());
        assert!(!gate
            .commit_with(&session, &mut history)
            .expect("second is no-op"));
        assert_eq!(engine.load(Ordering::SeqCst), 1);
        assert_eq!(model.load(Ordering::SeqCst), 0);
        history.undo().expect("undo");
        assert_eq!(model.load(Ordering::SeqCst), 0);
        history.redo().expect("redo");
        assert_eq!(model.load(Ordering::SeqCst), 1);
    }
}
