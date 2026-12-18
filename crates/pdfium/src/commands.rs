//! Executor-side current document and shared command DTOs.
//!
//! A command never captures an `FPDF_DOCUMENT` handle; the actor installs its
//! owned document here before running history.

use crate::{Document, EngineError, Result};
use arc_pdf_model::{PageId, WatermarkDefinition};

/// Send-safe description of one watermark commit.
#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkSnapshot {
    pub page: PageId,
    pub definition: WatermarkDefinition,
}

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
