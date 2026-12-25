use crate::impact::EditImpact;
use std::collections::VecDeque;

pub trait Command: std::fmt::Debug {
    fn label(&self) -> &'static str;
    fn execute(&self) -> super::Result<Box<dyn Command>>;
    fn touches_content(&self) -> bool {
        false
    }
}

#[derive(Debug)]
struct Entry {
    undo: Box<dyn Command>,
    redo: Box<dyn Command>,
    impact: EditImpact,
}

pub const DEFAULT_UNDO_LIMIT: usize = 100;

#[derive(Debug)]
pub struct UndoStack {
    undo: VecDeque<Entry>,
    redo: VecDeque<Entry>,
    limit: usize,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new(DEFAULT_UNDO_LIMIT)
    }
}

impl UndoStack {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            limit: limit.max(1),
        }
    }

    pub fn register(&mut self, undo: Box<dyn Command>, redo: Box<dyn Command>, impact: EditImpact) {
        if self.undo.len() >= self.limit {
            self.undo.pop_front();
        }
        self.undo.push_back(Entry { undo, redo, impact });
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

    pub fn undo(&mut self) -> super::Result<Option<EditImpact>> {
        let Some(entry) = self.undo.pop_back() else {
            return Ok(None);
        };
        match entry.undo.execute() {
            Ok(new_redo) => {
                let impact = entry.impact.clone();
                self.redo.push_back(Entry {
                    undo: entry.redo,
                    redo: new_redo,
                    impact: entry.impact,
                });
                Ok(Some(impact))
            }
            Err(error) => {
                self.undo.push_back(entry);
                Err(error)
            }
        }
    }

    pub fn redo(&mut self) -> super::Result<Option<EditImpact>> {
        let Some(entry) = self.redo.pop_back() else {
            return Ok(None);
        };
        match entry.redo.execute() {
            Ok(new_undo) => {
                let impact = entry.impact.clone();
                self.undo.push_back(Entry {
                    undo: new_undo,
                    redo: entry.undo,
                    impact: entry.impact,
                });
                Ok(Some(impact))
            }
            Err(error) => {
                self.redo.push_back(entry);
                Err(error)
            }
        }
    }

    pub fn remove_session_actions(&mut self, token: usize) {
        self.undo
            .retain(|entry| entry.undo.session_token() != token);
        self.redo
            .retain(|entry| entry.redo.session_token() != token);
    }
}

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
            EditImpact::all(crate::Scope::Content),
        );
        assert_eq!(value.load(Ordering::SeqCst), 1);
        let impact = stack.undo().expect("undo");
        assert_eq!(impact, Some(EditImpact::all(crate::Scope::Content)));
        assert_eq!(value.load(Ordering::SeqCst), 0);
        stack.redo().expect("redo");
        assert_eq!(value.load(Ordering::SeqCst), 1);
        stack.undo().expect("undo again");
        assert_eq!(stack.undo().expect("no-op on empty"), None);
        assert_eq!(value.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn default_stack_keeps_hundred_steps_for_consecutive_undo_and_redo() {
        let value = Arc::new(AtomicUsize::new(0));
        let mut stack = UndoStack::default();
        for _ in 0..(DEFAULT_UNDO_LIMIT + 1) {
            value.fetch_add(1, Ordering::SeqCst);
            stack.register(
                Box::new(Counter {
                    target: value.clone(),
                    delta: -1,
                }),
                Box::new(Counter {
                    target: value.clone(),
                    delta: 1,
                }),
                EditImpact::all(crate::Scope::Comments),
            );
        }
        assert_eq!(value.load(Ordering::SeqCst), 101);
        for expected in (1..=100).rev() {
            stack.undo().expect("undo");
            assert_eq!(value.load(Ordering::SeqCst), expected);
        }
        assert!(!stack.can_undo());
        assert_eq!(
            value.load(Ordering::SeqCst),
            1,
            "capacity evicts the oldest entry"
        );
        stack.undo().expect("no-op on empty");
        assert_eq!(value.load(Ordering::SeqCst), 1);
        assert!(stack.can_redo());
        for expected in 2..=101 {
            stack.redo().expect("redo");
            assert_eq!(value.load(Ordering::SeqCst), expected);
        }
        assert!(!stack.can_redo());
        stack.redo().expect("no-op on empty redo");
        assert_eq!(value.load(Ordering::SeqCst), 101);
    }

    #[derive(Debug)]
    struct Failing {
        label: &'static str,
    }

    impl Command for Failing {
        fn label(&self) -> &'static str {
            self.label
        }
        fn execute(&self) -> super::super::Result<Box<dyn Command>> {
            Err(crate::EngineError::new("boom"))
        }
    }

    #[derive(Debug)]
    struct FailOnUndo;

    impl Command for FailOnUndo {
        fn label(&self) -> &'static str {
            "fail on undo"
        }
        fn execute(&self) -> super::super::Result<Box<dyn Command>> {
            Ok(Box::new(Failing {
                label: "failing redo",
            }))
        }
    }

    #[test]
    fn failed_undo_and_redo_keep_history_entries() {
        let mut stack = UndoStack::new(4);
        stack.register(
            Box::new(Failing {
                label: "failing undo",
            }),
            Box::new(Failing {
                label: "unused redo",
            }),
            EditImpact::full(),
        );
        assert!(stack.undo().is_err());
        assert!(stack.can_undo());
        assert!(!stack.can_redo());
        assert_eq!(stack.undo_label(), Some("failing undo"));
        assert_eq!(stack.redo_label(), None);
        assert!(stack.undo().is_err());
        assert!(stack.can_undo(), "second failure also preserves the entry");
        assert!(!stack.can_redo());

        let mut stack = UndoStack::new(4);
        stack.register(
            Box::new(FailOnUndo),
            Box::new(Failing {
                label: "unused redo",
            }),
            EditImpact::full(),
        );
        stack.undo().expect("undo succeeds and moves to redo");
        assert!(!stack.can_undo());
        assert!(stack.can_redo());
        assert!(stack.redo().is_err());
        assert!(!stack.can_undo());
        assert!(stack.can_redo());
        assert_eq!(stack.redo_label(), Some("failing redo"));
        assert!(stack.redo().is_err());
        assert!(stack.can_redo(), "redo entry remains after failure");
        assert!(!stack.can_undo());
    }
}
