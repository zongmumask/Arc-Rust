//! Undo/redo command infrastructure for the L2 wrapper.
//!
//! Mirrors ArcPDFKit's command pattern: a command owns the replay parameters
//! for both directions, and the per-document history keeps undo and redo
//! stacks symmetrical. Returning from `undo`/`redo` leaves the in-memory model
//! consistent; persistence is a later, explicit step.

use std::collections::VecDeque;

/// An executable, reversible editing command.
pub trait Command: std::fmt::Debug {
    fn label(&self) -> &'static str;
    /// Apply the command, returning its inverse. The inverse captures all
    /// replay parameters so undo never depends on ephemeral view state.
    fn execute(&self) -> super::Result<Box<dyn Command>>;
    /// Whether replaying this command rewrites page content (text objects).
    /// Content commands must advance the content generation so the view drops
    /// stale tiles; annotation-only commands keep the cheap annotation path.
    fn touches_content(&self) -> bool {
        false
    }
}

/// One history entry; both fields own their command, matching the Swift
/// "action lifetime = undo item lifetime" invariant.
#[derive(Debug)]
struct Entry {
    undo: Box<dyn Command>,
    redo: Box<dyn Command>,
}

/// Per-document undo/redo stacks. UI/model code registers commands; the
/// engine serial segment must not touch this type.
#[derive(Debug, Default)]
pub struct UndoStack {
    undo: VecDeque<Entry>,
    redo: VecDeque<Entry>,
    limit: usize,
    /// Whether the most recent undo/redo replay rewrote page content, so the
    /// editor can advance the content generation (and repaint) accordingly.
    last_content_touched: bool,
}

impl UndoStack {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            limit: limit.max(1),
            last_content_touched: false,
        }
    }

    /// Whether the last `undo`/`redo` replay touched page content.
    pub fn last_content_touched(&self) -> bool {
        self.last_content_touched
    }

    /// Register the result of an executed command. The caller supplies the
    /// inverse returned by `Command::execute`.
    pub fn register(&mut self, undo: Box<dyn Command>, redo: Box<dyn Command>) {
        if self.undo.len() >= self.limit {
            self.undo.pop_front();
        }
        self.undo.push_back(Entry { undo, redo });
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.back().map(|entry| entry.undo.label())
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.back().map(|entry| entry.redo.label())
    }

    /// Execute the inverse, then symmetrically register the redo side. The
    /// inverse may itself return a different inverse; prefer it when present
    /// so repeated undo/redo keeps working after parameter-changing executors.
    pub fn undo(&mut self) -> super::Result<()> {
        self.last_content_touched = false;
        let Some(entry) = self.undo.pop_back() else {
            return Ok(());
        };
        let touches_content = entry.undo.touches_content();
        let new_redo = entry.undo.execute()?;
        self.redo.push_back(Entry {
            undo: entry.redo,
            redo: new_redo,
        });
        self.last_content_touched = touches_content;
        Ok(())
    }

    pub fn redo(&mut self) -> super::Result<()> {
        self.last_content_touched = false;
        let Some(entry) = self.redo.pop_back() else {
            return Ok(());
        };
        let touches_content = entry.redo.touches_content();
        let new_undo = entry.redo.execute()?;
        self.undo.push_back(Entry {
            undo: new_undo,
            redo: entry.undo,
        });
        self.last_content_touched = touches_content;
        Ok(())
    }

    /// Drop undo entries owned by a temporary session token while preserving
    /// committed model-level entries. The token identity is the grouping key.
    pub fn remove_session_actions(&mut self, token: usize) {
        self.undo
            .retain(|entry| entry.undo.session_token() != token);
        self.redo
            .retain(|entry| entry.redo.session_token() != token);
    }
}

/// Default hook for commands that don't belong to a temporary session.
pub trait CommandExt: Command {
    fn session_token(&self) -> usize {
        0
    }
}
impl<T: Command + ?Sized> CommandExt for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Debug)]
    struct Counter {
        target: Arc<AtomicUsize>,
        delta: isize,
    }

    impl Command for Counter {
        fn label(&self) -> &'static str {
            "counter"
        }
        fn execute(&self) -> super::super::Result<Box<dyn Command>> {
            self.target.store(
                self.target
                    .load(Ordering::SeqCst)
                    .wrapping_add(self.delta as usize),
                Ordering::SeqCst,
            );
            Ok(Box::new(Counter {
                target: self.target.clone(),
                delta: -self.delta,
            }))
        }
    }

    #[test]
    fn undo_redo_are_symmetrical_and_idempotent_at_empty() {
        let value = Arc::new(AtomicUsize::new(0));
        let mut stack = UndoStack::new(4);
        let inverse = Command::execute(&Counter {
            target: value.clone(),
            delta: 1,
        })
        .expect("execute");
        stack.register(
            Box::new(Counter {
                target: value.clone(),
                delta: -1,
            }),
            inverse,
        );
        assert_eq!(value.load(Ordering::SeqCst), 1);
        stack.undo().expect("undo");
        assert_eq!(value.load(Ordering::SeqCst), 0);
        stack.redo().expect("redo");
        assert_eq!(value.load(Ordering::SeqCst), 1);
        stack.undo().expect("undo again");
        stack.undo().expect("no-op on empty");
        assert_eq!(value.load(Ordering::SeqCst), 0);
    }
}
