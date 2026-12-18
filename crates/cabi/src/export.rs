use super::handle::*;
use super::types::*;
use arc_pdf_model::PageId;
use arc_pdfium::Raster;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

#[no_mangle]
pub extern "C" fn arcpdf_abi_version() -> u32 {
    ARCPDF_ABI_VERSION
}

/// Installs host injection slots. Must be called before first use; a second
/// call returns `ERR_ENGINE`. A null `hooks_ptr` installs empty slots.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_set_host_hooks(hooks_ptr: *const ArcPdfHostHooks) -> ArcPdfStatus {
    let mut guard = hooks().lock().expect("hooks lock");
    if guard.is_some() {
        return ArcPdfStatus::ERR_ENGINE;
    }
    let value = if hooks_ptr.is_null() {
        ArcPdfHostHooks {
            version: ARCPDF_ABI_VERSION,
            localize: None,
            ocr_resource: None,
            font_resource: None,
        }
    } else {
        // SAFETY: caller supplies a valid, initialized struct for the call.
        let value = unsafe { *hooks_ptr };
        if value.version != ARCPDF_ABI_VERSION {
            return ArcPdfStatus::ERR_INVALID_ARGUMENT;
        }
        value
    };
    *guard = Some(value);
    ArcPdfStatus::OK
}

/// Resolves a localized string through the installed hook (or the fallback).
#[no_mangle]
pub unsafe extern "C" fn arcpdf_resolve_string(
    key: *const c_char,
    fallback: *const c_char,
    out: *mut c_char,
    out_len: usize,
) -> ArcPdfStatus {
    let (Ok(key), Ok(fallback)) = (read_c_string(key), read_c_string(fallback)) else {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    };
    if out.is_null() || out_len == 0 {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    let callback = hooks().lock().expect("hooks lock").and_then(|h| h.localize);
    write_c_string(&resolve_string(callback, &key, &fallback), out, out_len);
    ArcPdfStatus::OK
}

/// Resolves an injected resource path (`ocr` / `font`) through the host hook.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_resource_path(
    kind: *const c_char,
    out: *mut c_char,
    out_len: usize,
) -> ArcPdfStatus {
    let Ok(kind) = read_c_string(kind) else {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    };
    if out.is_null() || out_len == 0 {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    let callback = {
        let guard = hooks().lock().expect("hooks lock");
        match (kind.as_str(), guard.as_ref()) {
            ("ocr", Some(hooks)) => hooks.ocr_resource,
            ("font", Some(hooks)) => hooks.font_resource,
            ("ocr" | "font", None) => None,
            _ => return ArcPdfStatus::ERR_INVALID_ARGUMENT,
        }
    };
    match locate_resource(callback, &kind) {
        Some(path) => {
            write_c_string(&path, out, out_len);
            ArcPdfStatus::OK
        }
        None => ArcPdfStatus::ERR_ENGINE,
    }
}

/// Opens a document from a UTF-8 path. Caller owns the returned handle.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_document_open(
    path: *const c_char,
    out: *mut ArcPdfDocument,
    error_out: *mut c_char,
    error_len: usize,
) -> ArcPdfStatus {
    if out.is_null() {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    let Ok(path) = read_c_string(path) else {
        write_c_string("invalid UTF-8 path", error_out, error_len);
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    };
    let owned = PathBuf::from(Path::new(&path));
    with_state(|state| match state.runtime.open_document(&owned) {
        Ok(document) => {
            let slot = next_slot(&state.documents);
            if slot == state.documents.len() {
                state.documents.push(Some(document));
            } else {
                state.documents[slot] = Some(document);
            }
            *out = ArcPdfDocument((slot as u64) + 1);
            ArcPdfStatus::OK
        }
        Err(error) => {
            write_c_string(&error.to_string(), error_out, error_len);
            ArcPdfStatus::ERR_ENGINE
        }
    })
}

/// Returns the page count as a value snapshot.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_document_page_count(
    handle: ArcPdfDocument,
    out: *mut u32,
) -> ArcPdfStatus {
    if out.is_null() {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    with_state(|state| match get_document(state, handle) {
        Ok(document) => {
            *out = document.page_count() as u32;
            ArcPdfStatus::OK
        }
        Err(status) => status,
    })
}

/// Closes a document handle and invalidates all page handles derived from it.
#[no_mangle]
pub extern "C" fn arcpdf_document_close(handle: ArcPdfDocument) -> ArcPdfStatus {
    with_state(|state| {
        let Ok(index) = (handle.0 as usize)
            .checked_sub(1)
            .ok_or(ArcPdfStatus::ERR_INVALID_HANDLE)
        else {
            return ArcPdfStatus::ERR_INVALID_HANDLE;
        };
        if index >= state.documents.len() || state.documents[index].is_none() {
            return ArcPdfStatus::ERR_INVALID_HANDLE;
        }
        state.documents[index] = None;
        ArcPdfStatus::OK
    })
}

/// Returns an opaque page handle for the requested index.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_page_load(
    document: ArcPdfDocument,
    page_index: u32,
    out: *mut ArcPdfPage,
    error_out: *mut c_char,
    error_len: usize,
) -> ArcPdfStatus {
    if out.is_null() {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    let status = with_state(|state| match get_document(state, document) {
        Ok(doc) if (page_index as usize) < doc.page_count() => ArcPdfStatus::OK,
        Ok(_) => {
            write_c_string("page index out of range", error_out, error_len);
            ArcPdfStatus::ERR_INVALID_ARGUMENT
        }
        Err(status) => status,
    });
    if status == ArcPdfStatus::OK {
        *out = ArcPdfPage((document.0 << 32) | page_index as u64);
    }
    status
}

/// Returns a page-size value snapshot in PDF points.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_page_size(page: ArcPdfPage, out: *mut ArcPdfRect) -> ArcPdfStatus {
    if out.is_null() {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    let Ok((document, index)) = decode_page(page) else {
        return ArcPdfStatus::ERR_INVALID_HANDLE;
    };
    with_state(|state| match get_document(state, document) {
        Ok(doc) => match doc.page_size(PageId(index)) {
            Ok((width, height)) => {
                *out = ArcPdfRect {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height,
                };
                ArcPdfStatus::OK
            }
            Err(_) => ArcPdfStatus::ERR_ENGINE,
        },
        Err(status) => status,
    })
}

/// Renders a page into a caller-owned ARGB buffer. The engine's visibility
/// guard is always true here; this is the minimal C ABI smoke render.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_page_render_argb(
    document: ArcPdfDocument,
    page_index: u32,
    scale: f32,
    pixels_out: *mut u8,
    pixels_capacity: usize,
    info_out: *mut ArcPdfRasterInfo,
    error_out: *mut c_char,
    error_len: usize,
) -> ArcPdfStatus {
    if pixels_out.is_null()
        || info_out.is_null()
        || !scale.is_finite()
        || scale <= 0.0
        || scale > 16.0
    {
        return ArcPdfStatus::ERR_INVALID_ARGUMENT;
    }
    with_state(|state| {
        let doc = match get_document(state, document) {
            Ok(doc) => doc,
            Err(status) => return status,
        };
        let raster: Raster = match doc.render_page(PageId(page_index), scale, &|| true) {
            Ok(raster) => raster,
            Err(error) => {
                write_c_string(&error.to_string(), error_out, error_len);
                return ArcPdfStatus::ERR_ENGINE;
            }
        };
        let needed = raster.width * raster.height * 4;
        if needed > pixels_capacity {
            write_c_string("pixel buffer too small", error_out, error_len);
            return ArcPdfStatus::ERR_INVALID_ARGUMENT;
        }
        std::ptr::copy_nonoverlapping(raster.pixels.as_ptr(), pixels_out, needed);
        *info_out = ArcPdfRasterInfo {
            width: raster.width as u32,
            height: raster.height as u32,
            stride: raster.stride,
        };
        ArcPdfStatus::OK
    })
}

/// Extracts up to `capacity` UTF-16 code units of page text into `out`.
/// Returns the number of code units written (0 on error).
#[no_mangle]
pub unsafe extern "C" fn arcpdf_page_text(
    document: ArcPdfDocument,
    page_index: u32,
    out: *mut u16,
    capacity: usize,
) -> usize {
    if out.is_null() || capacity == 0 {
        return 0;
    }
    with_state(|state| {
        let Ok(doc) = get_document(state, document) else {
            return 0;
        };
        let Ok(page) = doc.page(PageId(page_index)) else {
            return 0;
        };
        let Ok(text) = page.text_page() else {
            return 0;
        };
        let mut written = 0;
        for index in 0..text.char_count() {
            let Some(ch) = text.unicode_at(index) else {
                continue;
            };
            for unit in ch.encode_utf16(&mut [0u16; 2]) {
                if written >= capacity {
                    return written;
                }
                *out.add(written) = *unit;
                written += 1;
            }
        }
        written
    })
}

/// One-shot ABI smoke: open → render page 0 → extract text → close.
/// Returns `OK` only when every step succeeds with non-empty output.
#[no_mangle]
pub unsafe extern "C" fn arcpdf_smoke(
    path: *const c_char,
    error_out: *mut c_char,
    error_len: usize,
) -> ArcPdfStatus {
    let mut document = ArcPdfDocument(0);
    let status = arcpdf_document_open(path, &mut document, error_out, error_len);
    if status != ArcPdfStatus::OK {
        return status;
    }

    let page_size = with_state(|state| match get_document(state, document) {
        Ok(doc) => match doc.page_size(PageId(0)) {
            Ok((width, height)) => Ok((width, height)),
            Err(_) => Err(()),
        },
        Err(_) => Err(()),
    });
    let Ok((width_pt, height_pt)) = page_size else {
        write_c_string("smoke page size failed", error_out, error_len);
        arcpdf_document_close(document);
        return ArcPdfStatus::ERR_ENGINE;
    };
    let scale = 1.0f32;
    let width = (width_pt * scale).ceil().max(1.0) as usize;
    let height = (height_pt * scale).ceil().max(1.0) as usize;
    let capacity = width * height * 4;
    let mut pixels = vec![0u8; capacity];
    let mut info = ArcPdfRasterInfo {
        width: 0,
        height: 0,
        stride: 0,
    };
    let status = arcpdf_page_render_argb(
        document,
        0,
        1.0,
        pixels.as_mut_ptr(),
        pixels.len(),
        &mut info,
        error_out,
        error_len,
    );
    if status != ArcPdfStatus::OK {
        arcpdf_document_close(document);
        return status;
    }
    if pixels.iter().all(|byte| *byte == 0) {
        write_c_string("smoke render produced a blank page", error_out, error_len);
        arcpdf_document_close(document);
        return ArcPdfStatus::ERR_ENGINE;
    }
    let mut text = vec![0u16; 512];
    let text_len = arcpdf_page_text(document, 0, text.as_mut_ptr(), text.len());
    if text_len == 0 {
        write_c_string(
            "smoke text extraction produced no text",
            error_out,
            error_len,
        );
        arcpdf_document_close(document);
        return ArcPdfStatus::ERR_ENGINE;
    }
    arcpdf_document_close(document)
}
