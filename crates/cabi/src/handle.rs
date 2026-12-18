use super::types::*;
use arc_pdfium::PdfiumRuntime;
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::sync::{Mutex, OnceLock};

static HOST_HOOKS: OnceLock<Mutex<Option<ArcPdfHostHooks>>> = OnceLock::new();

pub(crate) fn hooks() -> &'static Mutex<Option<ArcPdfHostHooks>> {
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

pub(crate) struct AbiState {
    pub(crate) runtime: PdfiumRuntime,
    pub(crate) documents: Vec<Option<arc_pdfium::Document>>,
}

thread_local! {
    static STATE: RefCell<Option<AbiState>> = const { RefCell::new(None) };
}

pub(crate) fn with_state<R>(f: impl FnOnce(&mut AbiState) -> R) -> R {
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

pub(crate) fn next_slot(documents: &[Option<arc_pdfium::Document>]) -> usize {
    documents
        .iter()
        .position(Option::is_none)
        .unwrap_or(documents.len())
}

pub(crate) fn get_document(
    state: &mut AbiState,
    handle: ArcPdfDocument,
) -> Result<&mut arc_pdfium::Document, ArcPdfStatus> {
    let index = (handle.0 as usize)
        .checked_sub(1)
        .ok_or(ArcPdfStatus::ERR_INVALID_HANDLE)?;
    state
        .documents
        .get_mut(index)
        .and_then(Option::as_mut)
        .ok_or(ArcPdfStatus::ERR_INVALID_HANDLE)
}

pub(crate) fn decode_page(handle: ArcPdfPage) -> Result<(ArcPdfDocument, u32), ArcPdfStatus> {
    let slot = (handle.0 >> 32) as u32;
    if slot == 0 {
        return Err(ArcPdfStatus::ERR_INVALID_HANDLE);
    }
    Ok((ArcPdfDocument(slot as u64), handle.0 as u32))
}

pub(crate) fn write_c_string(value: &str, out: *mut c_char, capacity: usize) {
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

pub(crate) fn read_c_string(value: *const c_char) -> Result<String, ArcPdfStatus> {
    if value.is_null() {
        return Err(ArcPdfStatus::ERR_INVALID_ARGUMENT);
    }
    // SAFETY: caller supplies a NUL-terminated UTF-8 string for the call.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .map(ToOwned::to_owned)
        .map_err(|_| ArcPdfStatus::ERR_INVALID_ARGUMENT)
}

pub(crate) fn resolve_string(
    callback: Option<ArcPdfLocalizeFn>,
    key: &str,
    fallback: &str,
) -> String {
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

pub(crate) fn locate_resource(
    callback: Option<ArcPdfResourceLocatorFn>,
    kind: &str,
) -> Option<String> {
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
