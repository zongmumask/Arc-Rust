//! Direct PDF content-object edits used by Edit work mode.
//!
//! Swift's `ImageEditSession` / `VectorGraphicEditSession` operate on
//! `FPDF_PAGEOBJECT` and write the content stream. This module exposes the
//! same primitive operations through send-safe snapshots so the actor can
//! register symmetric undo commands.

use super::{serial, EngineError, Page, Result};
use arc_pdf_core::{PageId, Rect, Vec2};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::ffi::CString;
use std::os::raw::{c_int, c_uchar, c_ulong, c_void};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectMatrix {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl From<sys::FS_MATRIX> for ObjectMatrix {
    fn from(value: sys::FS_MATRIX) -> Self {
        Self {
            a: value.a,
            b: value.b,
            c: value.c,
            d: value.d,
            e: value.e,
            f: value.f,
        }
    }
}

impl From<ObjectMatrix> for sys::FS_MATRIX {
    fn from(value: ObjectMatrix) -> Self {
        Self {
            a: value.a,
            b: value.b,
            c: value.c,
            d: value.d,
            e: value.e,
            f: value.f,
        }
    }
}

impl From<super::PdfMatrix> for ObjectMatrix {
    fn from(value: super::PdfMatrix) -> Self {
        Self {
            a: value.a,
            b: value.b,
            c: value.c,
            d: value.d,
            e: value.e,
            f: value.f,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageEdit {
    pub page: PageId,
    pub path: std::path::PathBuf,
    pub rect: Rect,
    pub matrix: ObjectMatrix,
}

unsafe extern "C" fn read_block(
    param: *mut c_void,
    position: c_ulong,
    buffer: *mut c_uchar,
    size: c_ulong,
) -> c_int {
    let bytes = &*(param as *const Vec<u8>);
    let start = position as usize;
    let end = (start + size as usize).min(bytes.len());
    if start >= bytes.len() || end <= start {
        return 0;
    }
    std::ptr::copy_nonoverlapping(
        bytes.as_ptr().add(start),
        buffer,
        end - start,
    );
    1
}

/// Insert a JPEG/PNG image object at `rect` and return its object index.
pub fn create_image(page: &Page<'_>, edit: &ImageEdit) -> Result<usize> {
    let bytes = std::fs::read(&edit.path)
        .map_err(|error| EngineError::new(format!("read image failed: {error}")))?;
    let object = serial::with_pdfium(|| unsafe {
        sys::FPDFPageObj_NewImageObj(page.document_handle())
    });
    if object.is_null() {
        return Err(EngineError::new("FPDFPageObj_NewImageObj failed"));
    }
    let mut access = sys::FPDF_FILEACCESS {
        m_FileLen: bytes.len() as c_ulong,
        m_GetBlock: Some(read_block),
        m_Param: &bytes as *const Vec<u8> as *mut c_void,
    };
    let mut pages = [page.handle.as_ptr()];
    let loaded = serial::with_pdfium(|| unsafe {
        sys::FPDFImageObj_LoadJpegFileInline(pages.as_mut_ptr(), 1, object, &mut access)
    });
    if loaded == 0 {
        return Err(EngineError::new("FPDFImageObj_LoadJpegFileInline failed"));
    }
    let matrix: sys::FS_MATRIX = edit.matrix.into();
    serial::with_pdfium(|| unsafe { sys::FPDFPageObj_SetMatrix(object, &matrix) });
    if serial::with_pdfium(|| unsafe { sys::FPDFPage_InsertObject(page.handle.as_ptr(), object) }) == 0
    {
        return Err(EngineError::new("FPDFPage_InsertObject failed"));
    }
    serial::with_pdfium(|| unsafe { sys::FPDFPage_GenerateContent(page.handle.as_ptr()) });
    object_index(page, object)
}

/// Create an empty text object at a top-left page point. macOS
/// `TextCreateSession` shows an empty input box first and only writes a text
/// object when the user types; PDFium needs the object to exist before our
/// `TextModel` write-back can address it, so we insert it with no characters.
pub fn create_text(page: &Page<'_>, point: Vec2, font_size: f32) -> Result<usize> {
    let page_height = page.size()?.height;
    let font = CString::new("Helvetica").map_err(|_| EngineError::new("invalid font name"))?;
    let object = serial::with_pdfium(|| unsafe {
        sys::FPDFPageObj_NewTextObj(page.document_handle(), font.as_ptr(), font_size)
    });
    if object.is_null() {
        return Err(EngineError::new("FPDFPageObj_NewTextObj failed"));
    }
    let matrix = sys::FS_MATRIX {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: point.x,
        f: page_height - point.y,
    };
    serial::with_pdfium(|| unsafe { sys::FPDFPageObj_SetMatrix(object, &matrix) });
    if serial::with_pdfium(|| unsafe { sys::FPDFPage_InsertObject(page.handle.as_ptr(), object) })
        == 0
    {
        return Err(EngineError::new("FPDFPage_InsertObject failed for text"));
    }
    serial::with_pdfium(|| unsafe { sys::FPDFPage_GenerateContent(page.handle.as_ptr()) });
    object_index(page, object)
}

fn object_index(page: &Page<'_>, object: sys::FPDF_PAGEOBJECT) -> Result<usize> {
    let count = serial::with_pdfium(|| unsafe { sys::FPDFPage_CountObjects(page.handle.as_ptr()) });
    for index in 0..count {
        let candidate = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_GetObject(page.handle.as_ptr(), index)
        });
        if candidate == object {
            return Ok(index as usize);
        }
    }
    Err(EngineError::new("image object was not inserted"))
}

pub fn remove_object(page: &Page<'_>, index: usize) -> Result<()> {
    let object = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetObject(page.handle.as_ptr(), index as c_int)
    });
    if object.is_null() {
        return Err(EngineError::new("page object not found"));
    }
    if serial::with_pdfium(|| unsafe {
        sys::FPDFPage_RemoveObject(page.handle.as_ptr(), object)
    }) == 0
    {
        return Err(EngineError::new("FPDFPage_RemoveObject failed"));
    }
    serial::with_pdfium(|| unsafe { sys::FPDFPage_GenerateContent(page.handle.as_ptr()) });
    Ok(())
}

pub fn object_matrix(page: &Page<'_>, index: usize) -> Option<ObjectMatrix> {
    let object = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetObject(page.handle.as_ptr(), index as c_int)
    });
    if object.is_null() {
        return None;
    }
    let mut matrix = sys::FS_MATRIX {
        a: 1.,
        b: 0.,
        c: 0.,
        d: 1.,
        e: 0.,
        f: 0.,
    };
    if serial::with_pdfium(|| unsafe { sys::FPDFPageObj_GetMatrix(object, &mut matrix) }) == 0 {
        return None;
    }
    Some(matrix.into())
}

pub fn transform_object(page: &Page<'_>, index: usize, matrix: ObjectMatrix) -> Result<()> {
    let object = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetObject(page.handle.as_ptr(), index as c_int)
    });
    if object.is_null() {
        return Err(EngineError::new("page object not found"));
    }
    let value: sys::FS_MATRIX = matrix.into();
    serial::with_pdfium(|| unsafe { sys::FPDFPageObj_SetMatrix(object, &value) });
    serial::with_pdfium(|| unsafe { sys::FPDFPage_GenerateContent(page.handle.as_ptr()) });
    Ok(())
}

pub fn reorder_object(page: &Page<'_>, index: usize, new_index: usize) -> Result<()> {
    let object = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetObject(page.handle.as_ptr(), index as c_int)
    });
    if object.is_null() {
        return Err(EngineError::new("page object not found"));
    }
    if serial::with_pdfium(|| unsafe {
        ext::FPDFPage_ReorderObject(
            page.handle.as_ptr() as ext::FPDF_PAGE,
            object as ext::FPDF_PAGEOBJECT,
            new_index,
        )
    }) == 0
    {
        return Err(EngineError::new("FPDFPage_ReorderObject failed"));
    }
    serial::with_pdfium(|| unsafe { sys::FPDFPage_GenerateContent(page.handle.as_ptr()) });
    Ok(())
}

pub fn matrix_for_rect(rect: Rect) -> ObjectMatrix {
    ObjectMatrix {
        a: rect.size.width,
        b: 0.,
        c: 0.,
        d: rect.size.height,
        e: rect.origin.x,
        f: rect.origin.y,
    }
}

pub fn rotate(matrix: ObjectMatrix, clockwise: bool) -> ObjectMatrix {
    let direction = if clockwise { 1.0 } else { -1.0 };
    ObjectMatrix {
        a: matrix.b * direction,
        b: -matrix.a * direction,
        c: matrix.d * direction,
        d: -matrix.c * direction,
        e: matrix.e,
        f: matrix.f,
    }
}

pub fn flip(matrix: ObjectMatrix, horizontal: bool) -> ObjectMatrix {
    if horizontal {
        ObjectMatrix {
            a: -matrix.a,
            b: -matrix.b,
            c: matrix.c,
            d: matrix.d,
            e: matrix.e + matrix.a,
            f: matrix.f,
        }
    } else {
        ObjectMatrix {
            a: matrix.a,
            b: matrix.b,
            c: -matrix.c,
            d: -matrix.d,
            e: matrix.e,
            f: matrix.f + matrix.d,
        }
    }
}

pub fn translated(matrix: ObjectMatrix, delta: Vec2) -> ObjectMatrix {
    ObjectMatrix {
        e: matrix.e + delta.x,
        f: matrix.f + delta.y,
        ..matrix
    }
}

pub fn scaled(matrix: ObjectMatrix, width: f32, height: f32) -> ObjectMatrix {
    ObjectMatrix {
        a: matrix.a * (width / matrix.a.abs().max(1.0)),
        d: matrix.d * (height / matrix.d.abs().max(1.0)),
        ..matrix
    }
}
