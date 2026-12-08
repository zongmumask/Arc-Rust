//! Page-level document operations, ported from ArcPDFKit `Document`.
//!
//! Only the kernel-backed operations exposed by the Swift pod are provided:
//! rotate one page, delete one page (with a single-page PDF backup for undo),
//! and reorder pages via `FPDF_ReorderPages`. Every FPDF call runs inside the
//! serial domain; no `UndoManager` equivalent is touched here.

use super::{serial, Document, EngineError, Result};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::ffi::CString;
use std::os::raw::{c_int, c_ulong, c_void};

#[repr(C)]
struct MemoryWrite {
    header: sys::FPDF_FILEWRITE_,
    bytes: Vec<u8>,
    error: Option<EngineError>,
}

unsafe extern "C" fn write_block(
    self_ptr: *mut sys::FPDF_FILEWRITE_,
    data: *const c_void,
    size: c_ulong,
) -> c_int {
    if self_ptr.is_null() {
        return 0;
    }
    let state = &mut *(self_ptr.cast::<MemoryWrite>());
    if data.is_null() && size != 0 {
        state.error = Some(EngineError::new("page backup supplied null data"));
        return 0;
    }
    let bytes = std::slice::from_raw_parts(data.cast::<u8>(), size as usize);
    state.bytes.extend_from_slice(bytes);
    1
}

fn save_to_bytes(document: *mut sys::fpdf_document_t__) -> Result<Vec<u8>> {
    let mut state = MemoryWrite {
        header: sys::FPDF_FILEWRITE_ {
            version: 1,
            WriteBlock: Some(write_block),
        },
        bytes: Vec::new(),
        error: None,
    };
    let header = &mut state.header as *mut sys::FPDF_FILEWRITE_;
    let ok = unsafe { sys::FPDF_SaveAsCopy(document, header, 0) };
    if let Some(error) = state.error {
        return Err(error);
    }
    if ok == 0 {
        return Err(EngineError::new("FPDF_SaveAsCopy failed for page backup"));
    }
    Ok(state.bytes)
}

/// Rotate `index` clockwise 90° and return `(old_rotation, new_rotation)`.
pub fn rotate_page(document: &Document, index: usize) -> Result<(i32, i32)> {
    serial::with_pdfium(|| unsafe {
        let page = sys::FPDF_LoadPage(document.handle.as_ptr(), index as c_int);
        if page.is_null() {
            return Err(EngineError::new(format!("load page {index} for rotation failed")));
        }
        let old = sys::FPDFPage_GetRotation(page);
        if old < 0 {
            sys::FPDF_ClosePage(page);
            return Err(EngineError::new(format!("invalid rotation on page {index}")));
        }
        let next = (old + 1) % 4;
        sys::FPDFPage_SetRotation(page, next);
        sys::FPDF_ClosePage(page);
        Ok((old, next))
    })
}

/// Apply an absolute rotation. Used by undo/redo replay only.
pub fn set_page_rotation(document: &Document, index: usize, rotation: i32) -> Result<()> {
    serial::with_pdfium(|| unsafe {
        let page = sys::FPDF_LoadPage(document.handle.as_ptr(), index as c_int);
        if page.is_null() {
            return Err(EngineError::new(format!("load page {index} for rotation failed")));
        }
        sys::FPDFPage_SetRotation(page, rotation);
        sys::FPDF_ClosePage(page);
        Ok(())
    })
}

/// Delete one page. The page is first exported to a single-page PDF so undo
/// can re-import it at the same index, mirroring ArcPDFKit `DeletePageAction`.
pub fn delete_page(document: &Document, index: usize) -> Result<Vec<u8>> {
    serial::with_pdfium(|| unsafe {
        let count = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
        if index >= count || count <= 1 {
            return Err(EngineError::new("cannot delete page: invalid index or last page"));
        }
        let backup = sys::FPDF_CreateNewDocument();
        if backup.is_null() {
            return Err(EngineError::new("FPDF_CreateNewDocument failed"));
        }
        let range = CString::new(format!("{}", index + 1)).map_err(|_| {
            EngineError::new("page range contains a nul byte")
        })?;
        let imported = sys::FPDF_ImportPages(backup, document.handle.as_ptr(), range.as_ptr(), 0);
        let data = if imported != 0 {
            Some(save_to_bytes(backup)?)
        } else {
            None
        };
        sys::FPDF_CloseDocument(backup);
        let data = data.ok_or_else(|| EngineError::new("export page for undo failed"))?;
        sys::FPDFPage_Delete(document.handle.as_ptr(), index as c_int);
        Ok(data)
    })
}

/// Re-import a previously deleted page at `index`. Undo path only.
pub fn insert_page(document: &Document, data: &[u8], index: usize) -> Result<()> {
    serial::with_pdfium(|| unsafe {
        let source = sys::FPDF_LoadMemDocument(
            data.as_ptr() as *const c_void,
            data.len() as c_int,
            std::ptr::null(),
        );
        if source.is_null() {
            return Err(EngineError::new("load page backup for undo failed"));
        }
        let range = CString::new("1").unwrap();
        let ok = sys::FPDF_ImportPages(
            document.handle.as_ptr(),
            source,
            range.as_ptr(),
            index as c_int,
        );
        sys::FPDF_CloseDocument(source);
        if ok == 0 {
            return Err(EngineError::new("FPDF_ImportPages failed for undo"));
        }
        Ok(())
    })
}

/// Move one page and return `(old_order, new_order)` for a symmetric undo.
pub fn move_page(document: &Document, from: usize, to: usize) -> Result<(Vec<i32>, Vec<i32>)> {
    serial::with_pdfium(|| unsafe {
        let count = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
        if from >= count || to >= count {
            return Err(EngineError::new("cannot move page: invalid index"));
        }
        let old_order: Vec<i32> = (0..count as i32).collect();
        let mut new_order = old_order.clone();
        let page = new_order.remove(from);
        new_order.insert(to.min(new_order.len()), page);
        let handle = document.handle.as_ptr() as ext::FPDF_DOCUMENT;
        let ok = ext::FPDF_ReorderPages(handle, new_order.as_ptr(), new_order.len() as c_int);
        if ok == 0 {
            return Err(EngineError::new("FPDF_ReorderPages failed"));
        }
        Ok((old_order, new_order))
    })
}

/// Apply a stored page order. Used by move undo/redo replay.
pub fn reorder_pages(document: &Document, order: &[i32]) -> Result<()> {
    serial::with_pdfium(|| unsafe {
        let handle = document.handle.as_ptr() as ext::FPDF_DOCUMENT;
        let ok = ext::FPDF_ReorderPages(handle, order.as_ptr(), order.len() as c_int);
        if ok == 0 {
            return Err(EngineError::new("FPDF_ReorderPages failed during replay"));
        }
        Ok(())
    })
}
