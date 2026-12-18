//! P3 reader tool/session state machine.
//!
//! Mirrors the Swift `WorkMode` enum and the `UnifiedOverlayController` tool
//! switch order at the semantic level. This module holds UI/session metadata
//! only; PDFium work stays behind the actor using send-safe snapshots.

use arc_pdf_model::PageId;
use arc_pdf_worker::EditCommand;

/// Swift `ArcPDFKit.WorkMode` raw values (§5.8 of the migration spec).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum WorkMode {
    #[default]
    Read = 0,
    Markup = 1,
    Edit = 2,
    FillSign = 3,
    Redact = 4,
    PrepareForm = 5,
}

impl WorkMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Markup => "Markup",
            Self::Edit => "Edit",
            Self::FillSign => "Fill & Sign",
            Self::Redact => "Redact",
            Self::PrepareForm => "Prepare Form",
        }
    }

    /// Only edit mode currently has a concrete session producer; other modes
    /// fall back to read semantics until their tools are migrated.
    pub fn supports_edit_session(self) -> bool {
        matches!(self, Self::Edit)
    }
}

/// Which tool is active inside a work mode. The state machine keeps this as
/// data so future tools can be added without changing the save/session path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolKind {
    #[default]
    Read,
    Watermark,
    /// Text-edit tool. Its session carries an `EditText` snapshot pair built
    /// from the actor's immutable `TextModel`.
    Text,
    Image,
    Link,
    /// Transient text-selection tool. Selection is UI state and never enters
    /// the document session/commit path; the resulting markup is committed
    /// as a separate reversible command.
    TextSelect,
    /// Scroll-only tool, matching Swift `HandTool`.
    Hand,
    InkPen,
    InkHighlighter,
    Rectangle,
    Circle,
    Line,
    Arrow,
    StickyNote,
    Eraser,
    Stamp,
    /// Fill & Sign tools. Swift maps Text/Date to FreeText, Check/Cross/
    /// Signature/Stamp to text stamps (`/Name`), and drawn signatures to Ink.
    FillText,
    FillSignature,
    FillDate,
    FillCheck,
    FillCross,
    FillStamp,
    /// Image stamp tool (Swift `.image`); picks a file then drops a stamp.
    FillImage,
}

impl ToolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Watermark => "Watermark",
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Link => "Link",
            Self::TextSelect => "Select",
            Self::Hand => "Hand",
            Self::InkPen => "Pen",
            Self::InkHighlighter => "Highlighter",
            Self::Rectangle => "Rectangle",
            Self::Circle => "Circle",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::StickyNote => "Sticky Note",
            Self::Eraser => "Eraser",
            Self::Stamp => "Sticker",
            Self::FillText => "Text",
            Self::FillSignature => "Signature",
            Self::FillDate => "Date",
            Self::FillCheck => "Check",
            Self::FillCross => "Cross",
            Self::FillStamp => "Stamp",
            Self::FillImage => "Image",
        }
    }
}

/// One active session slot. At most one page may have an active session, as
/// required by `PageView.activeSession`.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveSession {
    pub page: PageId,
    pub id: u64,
    pub command: EditCommand,
}

/// The transition requested by the UI. `switch_tool` records the full order
/// from `UnifiedOverlayController`: clear alignment, commit active sessions,
/// end empty sessions, dismiss panel/clear selection, deactivate old tool,
/// activate new tool. Alignment/selection/panel work is recorded as flags for
/// the view layer; the state machine itself owns mode/tool/session changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SwitchReceipt {
    pub clear_alignment: bool,
    pub commit_active: bool,
    pub end_empty: bool,
    pub dismiss_panel: bool,
    pub clear_selection: bool,
    pub deactivated: Option<ToolKind>,
    pub activated: ToolKind,
}

/// Pure state machine. GPUI entities own it; no PDFium handle is involved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolState {
    mode: WorkMode,
    tool: ToolKind,
    session: Option<ActiveSession>,
}

impl ToolState {
    pub fn mode(&self) -> WorkMode {
        self.mode
    }

    pub fn tool(&self) -> ToolKind {
        self.tool
    }

    pub fn active_session(&self) -> Option<&ActiveSession> {
        self.session.as_ref()
    }

    /// Begin or replace the single active session. An empty command ends it.
    pub fn begin_session(&mut self, page: PageId, id: u64, command: EditCommand) {
        self.session = Some(ActiveSession { page, id, command });
    }

    /// End the active session. `commit` is decided by the caller after
    /// checking `isEmpty`; the state machine only drops its slot.
    pub fn end_session(&mut self) -> Option<ActiveSession> {
        self.session.take()
    }

    /// Commit-before-switch transaction. Non-empty sessions are returned for
    /// commit; empty sessions are returned for cleanup. The caller performs
    /// the actor work and then applies the new mode/tool.
    pub fn switch_tool(
        &mut self,
        mode: WorkMode,
        tool: ToolKind,
    ) -> (SwitchReceipt, Option<ActiveSession>) {
        // Derive the outgoing tool from the session command, not from the
        // mode: text sessions can be entered directly from read mode and
        // must not be mis-attributed as watermark on tool switch.
        if let Some(session) = &self.session {
            self.tool = match session.command {
                EditCommand::EditText(_) => ToolKind::Text,
                EditCommand::AddWatermark(_)
                | EditCommand::RemoveWatermark(_, _)
                | EditCommand::AddWatermarkGroup(_)
                | EditCommand::RemoveWatermarkGroup(_) => ToolKind::Watermark,
            };
        }
        let old_tool = self.tool;
        let session = self.session.take();
        let end_empty = matches!(&session, Some(active) if active.command.is_empty());
        let commit = session.filter(|active| !active.command.is_empty());
        let receipt = SwitchReceipt {
            clear_alignment: true,
            commit_active: commit.is_some(),
            end_empty,
            dismiss_panel: true,
            clear_selection: true,
            deactivated: (old_tool != tool).then_some(old_tool),
            activated: tool,
        };
        self.mode = mode;
        self.tool = tool;
        (receipt, commit)
    }

    /// ESC ends the session first, then clears creation mode (the tool falls
    /// back to read), matching Swift `EditController`.
    pub fn escape(&mut self) -> Option<ActiveSession> {
        let ended = self.session.take();
        self.mode = WorkMode::Read;
        self.tool = ToolKind::Read;
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{Size, WatermarkDefinition};

    fn add_command(id: &str) -> EditCommand {
        EditCommand::AddWatermark(Box::new(arc_pdf_worker::WatermarkEdit {
            page: PageId(0),
            definition: WatermarkDefinition {
                id: id.to_string(),
                text: Some(id.to_string()),
                ..Default::default()
            },
        }))
    }

    #[test]
    fn work_mode_raw_values_match_swift() {
        assert_eq!(WorkMode::Read as u8, 0);
        assert_eq!(WorkMode::Markup as u8, 1);
        assert_eq!(WorkMode::Edit as u8, 2);
        assert_eq!(WorkMode::FillSign as u8, 3);
        assert_eq!(WorkMode::Redact as u8, 4);
        assert_eq!(WorkMode::PrepareForm as u8, 5);
        let _ = Size::new(1.0, 1.0);
    }

    #[test]
    fn switch_commits_nonempty_session_and_activates_new_tool() {
        let mut state = ToolState::default();
        state.begin_session(PageId(0), 7, add_command("draft"));
        let (receipt, commit) = state.switch_tool(WorkMode::Read, ToolKind::Read);
        assert!(receipt.clear_alignment);
        assert!(receipt.commit_active);
        assert!(receipt.dismiss_panel && receipt.clear_selection);
        assert_eq!(receipt.deactivated, Some(ToolKind::Watermark));
        assert_eq!(commit.expect("committed").id, 7);
        assert_eq!(state.mode(), WorkMode::Read);
        assert_eq!(state.tool(), ToolKind::Read);
        assert!(state.active_session().is_none());
    }

    #[test]
    fn switch_returns_empty_session_for_cleanup_without_commit() {
        let mut state = ToolState::default();
        state.begin_session(
            PageId(0),
            1,
            EditCommand::RemoveWatermark(PageId(0), String::new()),
        );
        let (receipt, commit) = state.switch_tool(WorkMode::Read, ToolKind::Read);
        assert!(receipt.end_empty);
        assert!(!receipt.commit_active);
        assert!(commit.is_none());
    }

    #[test]
    fn escape_ends_session_before_clearing_mode() {
        let mut state = ToolState::default();
        state.begin_session(PageId(0), 3, add_command("draft"));
        let ended = state.escape().expect("session ended");
        assert_eq!(ended.id, 3);
        assert_eq!(state.mode(), WorkMode::Read);
        assert_eq!(state.tool(), ToolKind::Read);
    }
}
