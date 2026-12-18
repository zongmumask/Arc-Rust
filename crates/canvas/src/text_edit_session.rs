//! Text-edit session data model (L3 side, no PDFium, no GPUI widgets).
//!
//! Mirrors Swift `TextEditSession`: the session owns before/after immutable
//! snapshots, exposes a **dynamic** `isEmpty` (§8: the Swift baseline's
//! save-button state was wrong because `isEmpty` never tracked pending work),
//! and hosts a save-zero hook that clears pending state after a successful
//! write. The actual edit view is a separate concern; this module is the
//! contract the view binds to.

use arc_pdf_model::{PageId, TextModel};
use arc_pdf_worker::{EditCommand, TextEdit};

/// One text-edit session on a single page.
#[derive(Clone, Debug)]
pub struct TextEditSession {
    page: PageId,
    before: TextModel,
    current: TextModel,
    /// Set by `mark_saved` after a successful single-entry write.
    saved: bool,
}

impl TextEditSession {
    pub fn new(before: TextModel) -> Self {
        let page = before.page;
        Self {
            page,
            current: before.clone(),
            before,
            saved: false,
        }
    }

    pub fn page(&self) -> PageId {
        self.page
    }

    /// The immutable model currently shown by the edit view.
    pub fn current(&self) -> &TextModel {
        &self.current
    }

    pub fn before(&self) -> &TextModel {
        &self.before
    }

    /// Replace the working model with an edited copy. Callers must keep the
    /// order-isomorphic invariant (the model constructors enforce it).
    pub fn set_current(&mut self, model: TextModel) -> bool {
        if model.page != self.page || !model.is_order_isomorphic() {
            return false;
        }
        self.current = model;
        self.saved = false;
        true
    }

    /// Dynamic `isEmpty`: true until a semantic change differs from the
    /// captured baseline, and again after `mark_saved`.
    pub fn is_empty(&self) -> bool {
        self.saved
            || self.current.semantic_string() == self.before.semantic_string()
    }

    /// Build the reversible command for the current edit. Empty sessions
    /// produce an empty `EditText` that commit gates will ignore.
    pub fn command(&self) -> EditCommand {
        EditCommand::EditText(Box::new(TextEdit {
            before: self.before.clone(),
            after: self.current.clone(),
        }))
    }

    /// Save-zero hook: after the single write entry succeeds, the session
    /// reports empty again so the Save button state is accurate.
    pub fn mark_saved(&mut self) {
        self.saved = true;
        self.before = self.current.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{GlyphInfo, Rect, TextRun, Vec2};

    fn model(text: &str) -> TextModel {
        let run = TextRun {
            font_name: "Helvetica".into(),
            font_size: 12.0,
            matrix_e: 10.0,
            matrix_f: 10.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            glyphs: text
                .chars()
                .enumerate()
                .map(|(i, ch)| {
                    GlyphInfo::simple(
                        ch as u32,
                        ch,
                        Vec2::new(i as f32 * 6.0, 0.0),
                        Rect::new(i as f32 * 6.0, 0.0, 6.0, 12.0),
                    )
                })
                .collect(),
        };
        TextModel::from_runs(PageId(0), vec![run])
    }

    #[test]
    fn is_empty_tracks_changes_and_save_zero_hook() {
        let mut session = TextEditSession::new(model("Hello"));
        assert!(session.is_empty(), "fresh session has no edit");

        let edited = model("Hallo");
        assert!(session.set_current(edited));
        assert!(!session.is_empty(), "changed semantic text is pending");
        match session.command() {
            EditCommand::EditText(edit) => {
                assert_eq!(edit.before.semantic_string(), "Hello");
                assert_eq!(edit.after.semantic_string(), "Hallo");
            }
            _ => panic!("text session must produce an EditText command"),
        }

        session.mark_saved();
        assert!(session.is_empty(), "save zeroes pending state");
        assert_eq!(session.before().semantic_string(), "Hallo");
    }

    #[test]
    fn rejects_models_from_another_page_or_broken_order() {
        let mut session = TextEditSession::new(model("Hi"));
        let mut other_page = model("Yo");
        other_page.page = PageId(1);
        assert!(!session.set_current(other_page));
        let mut broken = model("Yo");
        broken.objects[0].char_end = 0;
        assert!(!session.set_current(broken));
    }
}
