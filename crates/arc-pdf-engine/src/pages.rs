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
use std::path::Path;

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

/// Insert one blank page of `width` x `height` PDF points at `index`.
/// `index == page_count` appends, mirroring PDFium's insertion semantics.
pub fn insert_blank_page(
    document: &Document,
    index: usize,
    width: f32,
    height: f32,
) -> Result<()> {
    serial::with_pdfium(|| unsafe {
        let count = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
        if index > count
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
        {
            return Err(EngineError::new(
                "cannot insert blank page: invalid index or page size",
            ));
        }
        let page = sys::FPDFPage_New(
            document.handle.as_ptr(),
            index as c_int,
            width as f64,
            height as f64,
        );
        if page.is_null() {
            return Err(EngineError::new("FPDFPage_New failed"));
        }
        // The page belongs to the document; dropping the handle just releases
        // this reference, as with FPDF_LoadPage elsewhere in the engine.
        sys::FPDF_ClosePage(page);
        Ok(())
    })
}

/// Import every page of the PDF at `path` into `document` at `index`.
/// Returns the number of pages actually inserted.
pub fn append_pages_from_path(
    document: &Document,
    path: &Path,
    index: usize,
) -> Result<usize> {
    let bytes = std::fs::read(path)
        .map_err(|error| EngineError::new(format!("read PDF for append failed: {error}")))?;
    serial::with_pdfium(|| unsafe {
        let source = sys::FPDF_LoadMemDocument(
            bytes.as_ptr() as *const c_void,
            bytes.len() as c_int,
            std::ptr::null(),
        );
        if source.is_null() {
            return Err(EngineError::new("load PDF for append failed"));
        }
        let result = (|| {
            let source_count = sys::FPDF_GetPageCount(source) as usize;
            let before = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
            if source_count == 0 || index > before {
                return Err(EngineError::new(
                    "cannot append pages: empty source or invalid index",
                ));
            }
            // A null page range imports all pages from the source document.
            let ok = sys::FPDF_ImportPages(
                document.handle.as_ptr(),
                source,
                std::ptr::null(),
                index as c_int,
            );
            let after = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
            if ok == 0 || after != before + source_count {
                // Best-effort rollback: leave the document as it was.
                for _ in 0..after.saturating_sub(before) {
                    sys::FPDFPage_Delete(document.handle.as_ptr(), index as c_int);
                }
                return Err(EngineError::new("FPDF_ImportPages failed while appending"));
            }
            Ok(source_count)
        })();
        sys::FPDF_CloseDocument(source);
        result
    })
}

/// Export the selected pages into one in-memory PDF. Used as the undo backup
/// for page insertions and deletions; no file is written.
pub fn export_pages(document: &Document, indices: &[usize]) -> Result<Vec<u8>> {
    serial::with_pdfium(|| unsafe {
        if indices.is_empty() {
            return Err(EngineError::new("cannot export pages: empty selection"));
        }
        let count = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
        let mut range = String::new();
        for &index in indices {
            if index >= count {
                return Err(EngineError::new(format!(
                    "cannot export page {index}: out of range"
                )));
            }
            if !range.is_empty() {
                range.push(',');
            }
            range.push_str(&(index + 1).to_string());
        }
        let range = CString::new(range)
            .map_err(|_| EngineError::new("page range contains a nul byte"))?;
        let backup = sys::FPDF_CreateNewDocument();
        if backup.is_null() {
            return Err(EngineError::new("FPDF_CreateNewDocument failed"));
        }
        let data = (|| {
            let imported = sys::FPDF_ImportPages(
                backup,
                document.handle.as_ptr(),
                range.as_ptr(),
                0,
            );
            if imported == 0 {
                return Err(EngineError::new("FPDF_ImportPages failed while exporting"));
            }
            save_to_bytes(backup)
        })();
        sys::FPDF_CloseDocument(backup);
        data
    })
}

/// Import pages from in-memory PDF bytes at `index`. `expected_count` guards
/// the undo/redo replay: a mismatch means the backup no longer describes the
/// insertion being replayed.
pub fn insert_pages_from_bytes(
    document: &Document,
    data: &[u8],
    index: usize,
    expected_count: usize,
) -> Result<()> {
    serial::with_pdfium(|| unsafe {
        let source = sys::FPDF_LoadMemDocument(
            data.as_ptr() as *const c_void,
            data.len() as c_int,
            std::ptr::null(),
        );
        if source.is_null() {
            return Err(EngineError::new("load page backup for insert failed"));
        }
        let result = (|| {
            let source_count = sys::FPDF_GetPageCount(source) as usize;
            let before = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
            if source_count != expected_count || index > before {
                return Err(EngineError::new(
                    "page backup count or insertion index does not match",
                ));
            }
            let ok = sys::FPDF_ImportPages(
                document.handle.as_ptr(),
                source,
                std::ptr::null(),
                index as c_int,
            );
            let after = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
            if ok == 0 || after != before + expected_count {
                for _ in 0..after.saturating_sub(before) {
                    sys::FPDFPage_Delete(document.handle.as_ptr(), index as c_int);
                }
                return Err(EngineError::new("FPDF_ImportPages failed while inserting"));
            }
            Ok(())
        })();
        sys::FPDF_CloseDocument(source);
        result
    })
}

/// Delete `count` consecutive pages starting at `index`. Unlike
/// [`delete_page`], this does not reject an empty result: an insertion undo may
/// legitimately remove the document's only page.
pub fn delete_pages(document: &Document, index: usize, count: usize) -> Result<()> {
    serial::with_pdfium(|| unsafe {
        let total = sys::FPDF_GetPageCount(document.handle.as_ptr()) as usize;
        if count == 0 || index > total || index + count > total {
            return Err(EngineError::new("cannot delete pages: invalid range"));
        }
        for _ in 0..count {
            sys::FPDFPage_Delete(document.handle.as_ptr(), index as c_int);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PdfiumRuntime;

    fn fixture() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf")
    }

    #[test]
    fn blank_page_insert_export_and_reimport_are_symmetric() {
        let runtime = PdfiumRuntime::init();
        let document = runtime.open_document(&fixture()).expect("open fixture");
        let before = document.page_count();

        insert_blank_page(&document, 1, 320.0, 480.0).expect("insert blank page");
        assert_eq!(document.page_count(), before + 1);
        let (width, height) = document
            .page_size(arc_pdf_core::PageId(1))
            .expect("blank page size");
        assert_eq!((width as f64).round(), 320.0);
        assert_eq!((height as f64).round(), 480.0);

        let backup = export_pages(&document, &[1]).expect("export inserted page");
        delete_pages(&document, 1, 1).expect("delete inserted page");
        assert_eq!(document.page_count(), before);

        insert_pages_from_bytes(&document, &backup, 1, 1).expect("re-import page");
        assert_eq!(document.page_count(), before + 1);
        let (width, height) = document
            .page_size(arc_pdf_core::PageId(1))
            .expect("restored page size");
        assert_eq!((width as f64).round(), 320.0);
        assert_eq!((height as f64).round(), 480.0);
    }

    #[test]
    fn append_from_path_imports_all_pages() {
        let runtime = PdfiumRuntime::init();
        let document = runtime.open_document(&fixture()).expect("open fixture");
        let source = runtime.open_document(&fixture()).expect("open source");
        let before = document.page_count();
        let source_count = source.page_count();
        drop(source);

        let inserted = append_pages_from_path(&document, &fixture(), before)
            .expect("append from path");
        assert_eq!(inserted, source_count);
        assert_eq!(document.page_count(), before + source_count);

        // A comma-separated range must round-trip through export/import.
        let subset = export_pages(&document, &[0, 1]).expect("export two pages");
        let target = runtime.open_document(&fixture()).expect("open target");
        let target_before = target.page_count();
        insert_pages_from_bytes(&target, &subset, 0, 2).expect("import two pages");
        assert_eq!(target.page_count(), target_before + 2);
    }
}

