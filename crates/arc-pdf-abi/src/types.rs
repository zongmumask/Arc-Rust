use std::os::raw::{c_char, c_int};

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
    pub const OK: Self = Self { code: 0 };
    pub const ERR_INVALID_HANDLE: Self = Self { code: 1 };
    pub const ERR_INVALID_ARGUMENT: Self = Self { code: 2 };
    pub const ERR_ENGINE: Self = Self { code: 3 };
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

