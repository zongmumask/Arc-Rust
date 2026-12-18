//! Undo/redo actions and history state for `PdfWindow`.
//!
//! Mirrors Swift's per-document UndoManager: actions are validated from the
//! actor's history, replay is async, and only annotation layers are rebuilt.

use super::PdfWindow;
use gpui::prelude::*;
use gpui::Context;

impl PdfWindow {
    /// Refresh the menu/toolbar undo-redo availability from the actor's
    /// per-document history, mirroring Swift's `validateMenuItem`.
    pub(crate) fn refresh_history_status(&mut self, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        cx.spawn(async move |this, cx| {
            let snapshot = actor.edit_snapshot().await;
            if let (Ok(Ok(snapshot)), Some(this)) = (snapshot, this.upgrade()) {
                cx.update_entity(&this, |window: &mut Self, cx| {
                    window.can_undo = snapshot.can_undo;
                    window.can_redo = snapshot.can_redo;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Undo one reversible command on the actor. Selection/panel state is
    /// cleared first, then only annotation layers are rebuilt; page pixels
    /// are untouched.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        // Leaving the edit surface first keeps the UI model in sync with the
        // model the undo command is about to install (macOS commits the
        // paragraph before replaying history).
        if self.text_session.is_some() {
            self.end_text_session(cx);
        }
        self.close_annotation_panel(cx);
        let actor = self.actor.clone();
        self.reader
            .update(cx, |reader, cx| reader.clear_selection(cx));
        cx.spawn(async move |this, cx| {
            let status = actor.undo().await.ok().and_then(Result::ok);
            let snapshot = actor.edit_snapshot().await.ok().and_then(Result::ok);
            let Some(this) = this.upgrade() else { return };
            cx.update_entity(&this, |window: &mut Self, cx| {
                if let Some(status) = status {
                    window.can_undo = status.can_undo;
                    window.can_redo = status.can_redo;
                    if status.applied {
                        window
                            .reader
                            .update(cx, |reader, cx| reader.reload_annotations(cx));
                    }
                }
                if let Some(snapshot) = snapshot {
                    window.reader.update(cx, |reader, cx| {
                        reader.set_content_generation(snapshot.content_generation, cx)
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Redo one reversible command. Symmetric to `undo`.
    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if self.text_session.is_some() {
            self.end_text_session(cx);
        }
        self.close_annotation_panel(cx);
        let actor = self.actor.clone();
        self.reader
            .update(cx, |reader, cx| reader.clear_selection(cx));
        cx.spawn(async move |this, cx| {
            let status = actor.redo().await.ok().and_then(Result::ok);
            let snapshot = actor.edit_snapshot().await.ok().and_then(Result::ok);
            let Some(this) = this.upgrade() else { return };
            cx.update_entity(&this, |window: &mut Self, cx| {
                if let Some(status) = status {
                    window.can_undo = status.can_undo;
                    window.can_redo = status.can_redo;
                    if status.applied {
                        window
                            .reader
                            .update(cx, |reader, cx| reader.reload_annotations(cx));
                    }
                }
                if let Some(snapshot) = snapshot {
                    window.reader.update(cx, |reader, cx| {
                        reader.set_content_generation(snapshot.content_generation, cx)
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}
