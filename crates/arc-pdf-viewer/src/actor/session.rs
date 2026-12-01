//! Send-safe four-phase session and reversible commands for the actor.
//!
//! Sessions and commands carry only owned snapshots. The PDFium worker
//! installs its owned document before executing a command; no raw PDFium
//! handle crosses the actor boundary.

use arc_pdf_engine::{
    apply_watermark, remove_watermark, Command, CommitPayload, EngineError, PdfSession, Result,
    TextEditSnapshot,
};

use super::edit::EditCommand;

/// Concrete four-phase session for one watermark edit.
#[derive(Debug)]
pub struct WatermarkSession {
    command: EditCommand,
    guid: String,
}

impl WatermarkSession {
    pub fn new(command: EditCommand) -> Self {
        let guid = match &command {
            EditCommand::AddWatermark(edit) => edit.definition.id.clone(),
            EditCommand::RemoveWatermark(_, guid) => guid.clone(),
            EditCommand::EditText(edit) => {
                if edit.is_empty() {
                    String::new()
                } else {
                    format!("text:{}", edit.page().0)
                }
            }
        };
        Self { command, guid }
    }

    pub fn guid(&self) -> &str {
        &self.guid
    }
}

impl PdfSession for WatermarkSession {
    type Data = CommitPayload;

    fn is_empty(&self) -> bool {
        self.guid.is_empty()
    }

    fn capture_commit_data(&self) -> Option<Self::Data> {
        (!self.guid.is_empty()).then(|| CommitPayload::new(self.command.clone()))
    }

    fn perform_commit(&self, data: Option<Self::Data>) -> Result<()> {
        let Some(payload) = data else {
            return Ok(());
        };
        let Some(command) = payload.as_any().downcast_ref::<EditCommand>() else {
            return Err(EngineError::new("invalid edit commit payload"));
        };
        match command {
            EditCommand::AddWatermark(edit) => {
                apply_watermark(&edit.to_engine())?;
            }
            EditCommand::RemoveWatermark(page, guid) => {
                remove_watermark(&arc_pdf_engine::WatermarkSnapshot {
                    page: *page,
                    definition: arc_pdf_core::WatermarkDefinition {
                        id: guid.clone(),
                        ..Default::default()
                    },
                })?;
            }
            EditCommand::EditText(edit) => {
                let snapshot = TextEditSnapshot {
                    page: edit.page(),
                    before: edit.before.clone(),
                    after: edit.after.clone(),
                };
                let (undo, _) = snapshot.commands();
                undo.execute()?;
            }
        }
        Ok(())
    }

    fn register_commit_undo(&self, _history: &mut arc_pdf_engine::UndoStack) {
        // The actor's save entry registers the command pair after the engine
        // segment; keep this hook a no-op so no undo can occur inside it.
    }

    fn cleanup(&mut self) {
        // Snapshot-only session: nothing to release.
    }
}

/// Build the symmetric undo/redo pair from one edit snapshot.
pub fn commands_for(command: &EditCommand) -> (Box<dyn Command>, Box<dyn Command>) {
    match command {
        EditCommand::EditText(edit) => {
            let snapshot = TextEditSnapshot {
                page: edit.page(),
                before: edit.before.clone(),
                after: edit.after.clone(),
            };
            snapshot.commands()
        }
        _ => (
            Box::new(ReplayCommand(command.clone())),
            Box::new(ReplayCommand(command.inverse())),
        ),
    }
}

#[derive(Debug)]
struct ReplayCommand(EditCommand);

impl Command for ReplayCommand {
    fn label(&self) -> &'static str {
        match self.0 {
            EditCommand::AddWatermark(_) => "Add watermark",
            EditCommand::RemoveWatermark(_, _) => "Remove watermark",
            EditCommand::EditText(_) => "Edit text",
        }
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let snapshot = match &self.0 {
            EditCommand::AddWatermark(edit) => edit.to_engine(),
            EditCommand::RemoveWatermark(page, guid) => arc_pdf_engine::WatermarkSnapshot {
                page: *page,
                definition: arc_pdf_core::WatermarkDefinition {
                    id: guid.clone(),
                    ..Default::default()
                },
            },
            EditCommand::EditText(edit) => {
                let snapshot = TextEditSnapshot {
                    page: edit.page(),
                    before: edit.before.clone(),
                    after: edit.after.clone(),
                };
                let (undo, _) = snapshot.commands();
                return undo.execute();
            }
        };
        match &self.0 {
            EditCommand::AddWatermark(_) => {
                apply_watermark(&snapshot)?;
            }
            EditCommand::RemoveWatermark(_, _) => {
                remove_watermark(&snapshot)?;
            }
            EditCommand::EditText(_) => unreachable!("text edits return above"),
        }
        Ok(Box::new(ReplayCommand(self.0.inverse())))
    }
}
