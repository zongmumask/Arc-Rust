#![allow(clippy::missing_safety_doc)]

//! Frozen C ABI for the Arc PDF engine (P0).
//!
//! Contract:
//! - Documents and pages are opaque integer handles. No Rust pointer, host
//!   object, or mutable state crosses the boundary.
//! - Geometry and status are plain C value snapshots.
//! - Hosts inject callbacks (localizer, OCR resource locator, font resource
//!   locator) by value; the ABI never reaches into host data structures.
//! - Engine handles are `!Send` and therefore live in thread-local ABI state.
//!   A handle is valid only on the thread that opened it, which mirrors the
//!   "handles pinned to the engine executor" invariant.
//! - Every engine call goes through the engine's process-wide serial domain.
//!
//! # Safety
//!
//! All `extern "C"` entry points taking raw pointers require those pointers to
//! be valid for the duration of the call: NUL-terminated UTF-8 for input
//! strings, writable buffers of the stated capacity for outputs, and handles
//! obtained from this ABI on the same thread. Violating these preconditions is
//! undefined behavior, as with any C API.

mod export;
mod handle;
mod types;

pub use export::*;
pub use handle::*;
pub use types::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::os::raw::c_int;
    use std::path::PathBuf;

    fn fixture_path() -> CString {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        CString::new(path.to_string_lossy().as_bytes()).expect("fixture path")
    }

    #[test]
    fn abi_version_is_stable() {
        assert_eq!(arcpdf_abi_version(), ARCPDF_ABI_VERSION);
    }

    #[test]
    fn smoke_open_render_text_close() {
        let path = fixture_path();
        let mut error = [0i8; 256];
        // SAFETY: all buffers outlive the call.
        let status = unsafe { arcpdf_smoke(path.as_ptr(), error.as_mut_ptr(), error.len()) };
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        assert_eq!(status, ArcPdfStatus::OK, "smoke failed: {message}");
    }

    #[test]
    fn resolve_string_uses_fallback_without_hooks() {
        let key = CString::new("missing").unwrap();
        let fallback = CString::new("fallback").unwrap();
        let mut out = [0i8; 64];
        // SAFETY: all strings and the buffer are valid for the call.
        let status = unsafe {
            arcpdf_resolve_string(
                key.as_ptr(),
                fallback.as_ptr(),
                out.as_mut_ptr(),
                out.len(),
            )
        };
        assert_eq!(status, ArcPdfStatus::OK);
        let resolved = unsafe { CStr::from_ptr(out.as_ptr()) }.to_string_lossy();
        assert_eq!(resolved, "fallback");
    }

    #[test]
    fn invalid_handle_is_rejected() {
        let status = unsafe { arcpdf_page_text(ArcPdfDocument(0), 0, std::ptr::null_mut(), 0) };
        assert_eq!(status, 0);
        assert_eq!(
            unsafe { arcpdf_document_page_count(ArcPdfDocument(0), std::ptr::null_mut()) },
            ArcPdfStatus::ERR_INVALID_ARGUMENT
        );
    }
}
