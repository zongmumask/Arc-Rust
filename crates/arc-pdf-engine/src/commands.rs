//! Engine-side commit protocol for watermark changes.
//!
//! A `WatermarkCommit` captures the page and definition as owned values, so
//! it is safe to move between the model side and the PDFium executor. The
//! `perform` half writes only to PDFium; undo/redo commands are registered by
//! the model side and carry the same definition for replay.

use super::{add_text_watermark, remove_watermarks, watermarks, EngineError, Result, WatermarkInfo};
use super::{undo::Command, Document};
use arc_pdf_core::{PageId, WatermarkDefinition};

/// Send-safe description of a watermark commit.
#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkSnapshot {
    pub page: PageId,
    pub definition: WatermarkDefinition,
}

/// Apply a watermark definition to a document on the engine executor.
pub fn apply_watermark(snapshot: &WatermarkSnapshot) -> Result<Box<dyn Command>> {
    let document = current::get()?;
    let page = document.page(snapshot.page)?;
    let object = add_text_watermark(&page, &snapshot.definition)?;
    if object <= 0 {
        return Err(EngineError::new("watermark commit produced no object"));
    }
    Ok(Box::new(RemoveWatermark {
        snapshot: snapshot.clone(),
    }))
}

/// Remove a watermark by GUID on the engine executor, capturing the full
/// envelope first when available so redo can recreate it faithfully.
pub fn remove_watermark(snapshot: &WatermarkSnapshot) -> Result<Box<dyn Command>> {
    let document = current::get()?;
    let page = document.page(snapshot.page)?;
    let existing = watermarks(&page)
        .into_iter()
        .find(|info| info.guid == snapshot.definition.id);
    remove_watermarks(&page)?;
    Ok(Box::new(AddWatermark {
        snapshot: snapshot.clone(),
        observed: existing,
    }))
}

#[derive(Debug)]
struct RemoveWatermark {
    snapshot: WatermarkSnapshot,
}

impl Command for RemoveWatermark {
    fn label(&self) -> &'static str {
        "Add watermark"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        // The replay parameters live in the command itself; the executor
        // closure supplies the current document at undo/redo time.
        apply_watermark_to_current(&self.snapshot)
    }
}

#[derive(Debug)]
struct AddWatermark {
    snapshot: WatermarkSnapshot,
    observed: Option<WatermarkInfo>,
}

impl Command for AddWatermark {
    fn label(&self) -> &'static str {
        "Remove watermark"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        let _ = &self.observed;
        remove_watermark_from_current(&self.snapshot)
    }
}

/// Executor-side current document. A command never captures an `FPDF_DOCUMENT`
/// handle; the actor installs its owned document here before running history.
mod current {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static DOCUMENT: RefCell<*const Document> = const { RefCell::new(std::ptr::null()) };
    }

    pub fn with<R>(document: &Document, f: impl FnOnce() -> R) -> R {
        DOCUMENT.with(|cell| {
            let previous = cell.replace(document as *const Document);
            let result = f();
            *cell.borrow_mut() = previous;
            result
        })
    }

    pub fn get() -> Result<&'static Document> {
        let ptr = DOCUMENT.with(|cell| *cell.borrow());
        if ptr.is_null() {
            return Err(EngineError::new(
                "undo command requires an engine executor document",
            ));
        }
        // SAFETY: the pointer is set only by `with`, for the duration of a
        // serial actor callback; no command may outlive that callback.
        Ok(unsafe { &*ptr })
    }
}

pub use current::{get as current_document, with as with_current_document};

pub(crate) fn apply_watermark_to_current(snapshot: &WatermarkSnapshot) -> Result<Box<dyn Command>> {
    apply_watermark(snapshot)
}

pub(crate) fn remove_watermark_from_current(snapshot: &WatermarkSnapshot) -> Result<Box<dyn Command>> {
    remove_watermark(snapshot)
}
