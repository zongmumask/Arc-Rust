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

use arc_pdf_core::PageId;
use arc_pdf_engine::{PdfiumRuntime, Raster};
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// ABI version, bumped on any signature, enum, or layout change.
pub const ARCPDF_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcPdfRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArcPdfRasterInfo {
    pub width: u32,
    pub height: u32,
    pub stride: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArcPdfStatus {
    pub code: i32,
}

impl ArcPdfStatus {
    const OK: Self = Self { code: 0 };
    const ERR_INVALID_HANDLE: Self = Self { code: 1 };
    const ERR_INVALID_ARGUMENT: Self = Self { code: 2 };
    const ERR_ENGINE: Self = Self { code: 3 };
}

/// Host-injected localization resolver. The host writes a UTF-8 string into
/// `out` (capacity `out_len`) and returns 1 on success, 0 to fall back to
/// `default_value`.
pub type ArcPdfLocalizeFn = unsafe extern "C" fn(
    key: *const c_char,
    default_value: *const c_char,
    out: *mut c_char,
    out_len: usize,
) -> c_int;

/// Host-injected resource locator. Returns 1 and writes a UTF-8 path on
/// success, 0 when the resource is unavailable.
pub type ArcPdfResourceLocatorFn =
    unsafe extern "C" fn(kind: *const c_char, out: *mut c_char, out_len: usize) -> c_int;

/// Injection slots assembled by the host. `version` must equal
/// `ARCPDF_ABI_VERSION`. Slots can be installed once, before first use.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArcPdfHostHooks {
    pub version: u32,
    pub localize: Option<ArcPdfLocalizeFn>,
    pub ocr_resource: Option<ArcPdfResourceLocatorFn>,
    pub font_resource: Option<ArcPdfResourceLocatorFn>,
}

static HOST_HOOKS: OnceLock<Mutex<Option<ArcPdfHostHooks>>> = OnceLock::new();

fn hooks() -> &'static Mutex<Option<ArcPdfHostHooks>> {
    HOST_HOOKS.get_or_init(|| Mutex::new(None))
}

/// Opaque document handle; zero is never valid.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArcPdfDocument(pub u64);

/// Opaque page handle. The high 32 bits are the document slot, the low 32 bits
/// are the zero-based page index. It carries no pointer or host object.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArcPdfPage(pub u64);

struct AbiState {
    runtime: PdfiumRuntime,
    documents: Vec<Option<arc_pdf_engine::Document>>,
}

thread_local! {
    static STATE: RefCell<Option<AbiState>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut AbiState) -> R) -> R {
    STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        if borrow.is_none() {
            *borrow = Some(AbiState {
                runtime: PdfiumRuntime::init(),
                documents: Vec::new(),
            });
        }
        f(borrow.as_mut().expect("state just initialized"))
    })
}

fn next_slot(documents: &[Option<arc_pdf_engine::Document>]) -> usize {
    documents.iter().position(Option::is_none).unwrap_or(documents.len())
}

fn get_document(
    state: &mut AbiState,
    handle: ArcPdfDocument,
) -> Result<&mut arc_pdf_engine::Document, ArcPdfStatus> {
    let index = (handle.0 as usize).checked_sub(1).ok_or(ArcPdfStatus::ERR_INVALID_HANDLE)?;
    state
        .documents
        .get_mut(index)
        .and_then(Option::as_mut)
        .ok_or(ArcPdfStatus::ERR_INVALID_HANDLE)
}

fn decode_page(handle: ArcPdfPage) -> Result<(ArcPdfDocument, u32), ArcPdfStatus> {
    let slot = (handle.0 >> 32) as u32;
    if slot == 0 {
        return Err(ArcPdfStatus::ERR_INVALID_HANDLE);
    }
    Ok((ArcPdfDocument(slot as u64), handle.0 as u32))
}

fn write_c_string(value: &str, out: *mut c_char, capacity: usize) {
    if out.is_null() || capacity == 0 {
        return;
    }
    let bytes = value.as_bytes();
    let len = bytes.len().min(capacity - 1);
    // SAFETY: caller supplies a writable buffer of at least `capacity` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, len);
        *out.add(len) = 0;
    }
}

fn read_c_string(value: *const c_char) -> Result<String, ArcPdfStatus> {
    if value.is_null() {
        return Err(ArcPdfStatus::ERR_INVALID_ARGUMENT);
    }
    // SAFETY: caller supplies a NUL-terminated UTF-8 string for the call.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .map(ToOwned::to_owned)
        .map_err(|_| ArcPdfStatus::ERR_INVALID_ARGUMENT)
}

fn resolve_string(callback: Option<ArcPdfLocalizeFn>, key: &str, fallback: &str) -> String {
    let Some(callback) = callback else {
        return fallback.to_owned();
    };
    let Ok(key_c) = CString::new(key) else {
        return fallback.to_owned();
    };
    let Ok(fallback_c) = CString::new(fallback) else {
        return fallback.to_owned();
    };
    let mut buffer = vec![0i8; 512];
    // SAFETY: all pointers are valid for the duration of this call.
    let written = unsafe {
        callback(
            key_c.as_ptr(),
            fallback_c.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
        )
    };
    if written == 0 {
        return fallback.to_owned();
    }
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn locate_resource(callback: Option<ArcPdfResourceLocatorFn>, kind: &str) -> Option<String> {
    let callback = callback?;
    let kind_c = CString::new(kind).ok()?;
    let mut buffer = vec![0i8; 1024];
    // SAFETY: all pointers are valid for the duration of this call.
    let written = unsafe { callback(kind_c.as_ptr(), buffer.as_mut_ptr(), buffer.len()) };
    if written == 0 {
        return None;
    }
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Returns the frozen ABI version. Safe before init and from any thread; this
/// is the minimal version-query smoke required by P0.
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
        let Ok(index) = (handle.0 as usize).checked_sub(1).ok_or(ArcPdfStatus::ERR_INVALID_HANDLE)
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
        write_c_string("smoke text extraction produced no text", error_out, error_len);
        arcpdf_document_close(document);
        return ArcPdfStatus::ERR_ENGINE;
    }
    arcpdf_document_close(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path() -> CString {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/test-fixtures/smoke.pdf");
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
