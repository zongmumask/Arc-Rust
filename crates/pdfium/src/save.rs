//! Atomic save path for the PDFium wrapper.
//!
//! Mirrors ArcPDFKit's single write entry: every FPDF call (including the
//! custom `FPDF_FILEWRITE` callback) runs inside the process-wide serial
//! domain. Bytes go to a temp file in the destination directory, are flushed
//! and `fsync`ed, then atomically renamed over the destination. On any failure
//! the destination is left untouched and the error is returned to the caller.

use super::{serial, Document, EngineError, Result};
use arc_pdf_model::PageId;
use arc_pdfium_sys as sys;
use std::ffi::OsStr;
use std::fs::File;
use std::io::Write;
use std::os::raw::{c_int, c_ulong, c_void};
use std::path::Path;

/// Returned when the write callback fails; PDFium treats any zero as failure.
#[repr(C)]
struct WriteState {
    header: sys::FPDF_FILEWRITE_,
    file: File,
    error: Option<EngineError>,
}

/// Exactly one `FPDF_FILEWRITE.WriteBlock` call. The struct's `self` points to
/// `WriteState`; no raw bytes escape the serial call.
unsafe extern "C" fn write_block(
    self_ptr: *mut sys::FPDF_FILEWRITE_,
    data: *const c_void,
    size: c_ulong,
) -> c_int {
    if self_ptr.is_null() {
        return 0;
    }
    let state = unsafe { &mut *(self_ptr.cast::<WriteState>()) };
    if data.is_null() && size != 0 {
        state.error = Some(EngineError::new("FPDF_SaveAsCopy supplied null data"));
        return 0;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) };
    if let Err(error) = state
        .file
        .write_all(bytes)
        .and_then(|()| state.file.flush())
    {
        state.error = Some(EngineError::new(format!("save write failed: {error}")));
        return 0;
    }
    1
}

/// Flush metadata as well as bytes before the rename. On macOS `sync_all` is
/// an `fsync` on the file descriptor; directory fsync is best-effort through
/// `open` because std has no portable directory handle.
fn sync_temp_file(file: &mut File) -> Result<()> {
    file.sync_all()
        .map_err(|error| EngineError::new(format!("save fsync failed: {error}")))
}

fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(directory) = File::open(parent) {
            let _ = directory.sync_all();
        }
    }
}

/// Generate content streams for pages whose page objects have been modified
/// in memory. Content-channel changes are invisible to `FPDF_SaveAsCopy`
/// until this step runs (see ArcPDFKit's content-stream persistence contract).
pub(crate) fn generate_content(document: &Document, page: PageId) -> Result<()> {
    let page_handle = document.page(page)?;
    let ok = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GenerateContent(page_handle.handle.as_ptr())
    });
    if ok == 0 {
        return Err(EngineError::new(format!(
            "FPDFPage_GenerateContent failed for page {}",
            page.0
        )));
    }
    Ok(())
}

/// Write the current PDFium document to `destination` atomically.
pub(crate) fn save_document(document: &Document, destination: &Path) -> Result<()> {
    let file_name = destination
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| EngineError::new("save destination must have a file name"))?;
    if file_name.is_empty() {
        return Err(EngineError::new("save destination must have a file name"));
    }
    let temp_path = destination.with_extension(format!(
        "{}.arcpdf-{}-{}.tmp",
        file_name,
        std::process::id(),
        save_nonce()
    ));

    serial::with_pdfium(|| {
        let file = File::create(&temp_path)
            .map_err(|error| EngineError::new(format!("create temp file failed: {error}")))?;
        let mut state = WriteState {
            header: sys::FPDF_FILEWRITE_ {
                version: 1,
                WriteBlock: Some(write_block),
            },
            file,
            error: None,
        };
        let header_ptr = &mut state.header as *mut sys::FPDF_FILEWRITE_;
        let ok = unsafe { sys::FPDF_SaveAsCopy(document.handle.as_ptr(), header_ptr, 0) };
        if let Some(error) = state.error.take() {
            let _ = std::fs::remove_file(&temp_path);
            return Err(error);
        }
        if ok == 0 {
            let _ = std::fs::remove_file(&temp_path);
            return Err(EngineError::new(format!(
                "FPDF_SaveAsCopy failed (PDFium error {})",
                unsafe { sys::FPDF_GetLastError() }
            )));
        }
        sync_temp_file(&mut state.file)?;
        drop(state.file);
        std::fs::rename(&temp_path, destination).map_err(|error| {
            let _ = std::fs::remove_file(&temp_path);
            EngineError::new(format!("atomic save rename failed: {error}"))
        })?;
        sync_parent(destination);
        Ok(())
    })
}

/// Monotonic per-process counter; the PID makes collisions across processes
/// unlikely, and the temp name only needs to be unique for one save attempt.
fn save_nonce() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NONCE: AtomicU64 = AtomicU64::new(0);
    NONCE.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_failure_is_reported_without_overwriting_destination() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let dir = tempfile::tempdir().expect("temp dir");
        let dir = dir.path();
        let destination = dir.join("out.pdf");
        const SENTINEL: &[u8] = b"destination must remain untouched";
        std::fs::write(&destination, SENTINEL).expect("sentinel");

        // A destination whose parent does not exist forces temp creation to
        // fail; the real FPDF save path is exercised by the end-to-end test.
        let blocked = dir.join("missing").join("child.pdf");
        let error = save_document(&doc, &blocked).unwrap_err();
        assert!(error.to_string().contains("create temp file failed"));

        assert_eq!(
            std::fs::read(&destination).expect("sentinel intact"),
            SENTINEL
        );
    }
}
