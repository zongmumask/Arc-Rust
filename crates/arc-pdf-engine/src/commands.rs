//! Engine-side commit protocol for watermark changes.
//!
//! A `WatermarkCommit` captures the page and definition as owned values, so
//! it is safe to move between the model side and the PDFium executor. The
//! `perform` half writes only to PDFium; undo/redo commands are registered by
//! the model side and carry the same definition for replay.

use super::{
    add_watermark, remove_watermark_by_guid, watermarks, EngineError, Result, WatermarkInfo,
};
use super::{undo::Command, Document};
use arc_pdf_core::{PageId, WatermarkDefinition};

/// Send-safe description of one watermark commit.
#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkSnapshot {
    pub page: PageId,
    pub definition: WatermarkDefinition,
}

/// Apply one watermark definition to a document on the engine executor.
pub fn apply_watermark(snapshot: &WatermarkSnapshot) -> Result<Box<dyn Command>> {
    let document = current::get()?;
    let page = document.page(snapshot.page)?;
    let object = add_watermark(&page, &snapshot.definition)?;
    if object <= 0 {
        return Err(EngineError::new("watermark commit produced no object"));
    }
    Ok(Box::new(RemoveWatermark {
        snapshot: snapshot.clone(),
    }))
}

/// Remove a watermark by GUID on the engine executor. Other envelopes on the
/// same page remain intact.
pub fn remove_watermark(snapshot: &WatermarkSnapshot) -> Result<Box<dyn Command>> {
    let document = current::get()?;
    let page = document.page(snapshot.page)?;
    let existing = watermarks(&page)
        .into_iter()
        .find(|info| info.guid == snapshot.definition.id);
    remove_watermark_by_guid(&page, &snapshot.definition.id)?;
    Ok(Box::new(AddWatermark {
        snapshot: snapshot.clone(),
        observed: existing,
    }))
}

/// Apply a logical watermark group (one definition across multiple pages) as
/// one reversible engine command, matching macOS `WatermarkManager.apply`.
pub fn apply_watermark_group(snapshots: &[WatermarkSnapshot]) -> Result<Box<dyn Command>> {
    for snapshot in snapshots {
        let _ = apply_watermark(snapshot)?;
    }
    Ok(Box::new(AddWatermarkGroup {
        snapshots: snapshots.to_vec(),
    }))
}

/// Remove a logical watermark group as one reversible engine command.
pub fn remove_watermark_group(snapshots: &[WatermarkSnapshot]) -> Result<Box<dyn Command>> {
    for snapshot in snapshots {
        let _ = remove_watermark(snapshot)?;
    }
    Ok(Box::new(RemoveWatermarkGroup {
        snapshots: snapshots.to_vec(),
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
        if let Some(info) = &self.observed {
            let restored = WatermarkSnapshot {
                page: self.snapshot.page,
                definition: definition_from_info(info, &self.snapshot.definition),
            };
            return apply_watermark_to_current(&restored);
        }
        apply_watermark_to_current(&self.snapshot)
    }
}

#[derive(Debug)]
struct RemoveWatermarkGroup {
    snapshots: Vec<WatermarkSnapshot>,
}

impl Command for RemoveWatermarkGroup {
    fn label(&self) -> &'static str {
        "Remove watermark group"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        remove_watermark_group_to_current(&self.snapshots)
    }
}

#[derive(Debug)]
struct AddWatermarkGroup {
    snapshots: Vec<WatermarkSnapshot>,
}

impl Command for AddWatermarkGroup {
    fn label(&self) -> &'static str {
        "Add watermark group"
    }

    fn execute(&self) -> Result<Box<dyn Command>> {
        apply_watermark_group_to_current(&self.snapshots)
    }
}

/// PDFium stores a small envelope, not every panel field. Reconstruct what it
/// can and keep the original panel definition for values that cannot be read
/// back (spacing/anchor/offset/flatten), matching macOS's manager behaviour.
fn definition_from_info(info: &WatermarkInfo, original: &WatermarkDefinition) -> WatermarkDefinition {
    let mut definition = original.clone();
    definition.id = info.guid.clone();
    definition.opacity = info.opacity as f64;
    definition.rotation = info.rotation_deg as f64;
    definition.layout = if info.tiles_x > 1 || info.tiles_y > 1 {
        arc_pdf_core::WatermarkLayout::Grid
    } else {
        arc_pdf_core::WatermarkLayout::Single
    };
    definition.color = Some(arc_pdf_core::WatermarkColor {
        red: info.red as f64,
        green: info.green as f64,
        blue: info.blue as f64,
        alpha: 1.0,
    });
    if !info.is_image {
        definition.text = Some(info.text.clone());
        definition.font = Some(arc_pdf_core::WatermarkFont {
            postscript_name: if info.font_name.is_empty() {
                "Helvetica".to_string()
            } else {
                info.font_name.clone()
            },
            rel_size: definition.font.as_ref().map(|f| f.rel_size).unwrap_or(0.08),
            bold: info.font_name.contains("Bold"),
            italic: info.font_name.contains("Oblique") || info.font_name.contains("Italic"),
        });
    }
    definition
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

pub(crate) fn apply_watermark_group_to_current(
    snapshots: &[WatermarkSnapshot],
) -> Result<Box<dyn Command>> {
    apply_watermark_group(snapshots)
}

pub(crate) fn remove_watermark_group_to_current(
    snapshots: &[WatermarkSnapshot],
) -> Result<Box<dyn Command>> {
    remove_watermark_group(snapshots)
}
