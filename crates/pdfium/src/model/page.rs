//! Rust equivalent of ArcPDFKit's `Page` handle wrapper.

use crate::{serial, BitmapGuard};
use crate::{Document, TextPage};
use crate::{EngineError, Raster, Result};
use arc_pdf_model::PageId;
use arc_pdfium_sys as sys;
use std::ptr::NonNull;

/// Stable diagnostic colour for one page-space render region. Deriving it from
/// the region coordinates keeps each tile distinguishable across redraws
/// instead of flickering with a fresh random value.
#[allow(dead_code)]
pub fn region_background_color(page_id: u32, x_pt: f32, y_pt: f32, scale: f32) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for value in [page_id, x_pt.to_bits(), y_pt.to_bits(), scale.to_bits()] {
        for byte in value.to_le_bytes() {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    let r = 0x80u8 | (hash & 0x7F) as u8;
    let g = 0x80u8 | ((hash >> 8) & 0x7F) as u8;
    let b = 0x80u8 | ((hash >> 16) & 0x7F) as u8;
    0xFF00_0000 | ((r as u64) << 16) | ((g as u64) << 8) | b as u64
}

/// A loaded `FPDF_PAGE`. The borrow of `Document` keeps the owner alive.
pub struct Page<'doc> {
    pub(crate) handle: NonNull<sys::fpdf_page_t__>,
    pub(crate) id: PageId,
    _doc: &'doc Document,
}

impl<'doc> Page<'doc> {
    pub(crate) fn load(document: &'doc Document, id: PageId) -> Result<Self> {
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDF_LoadPage(document.handle.as_ptr(), id.0 as std::os::raw::c_int)
        });
        let handle = NonNull::new(handle)
            .ok_or_else(|| EngineError::new(format!("FPDF_LoadPage failed for page {}", id.0)))?;
        Ok(Self {
            handle,
            id,
            _doc: document,
        })
    }

    pub fn id(&self) -> PageId {
        self.id
    }

    /// Raw page handle for functional crates implementing FPDF operations.
    /// Callers must wrap FPDF calls in [`crate::with_pdfium`].
    pub fn handle(&self) -> sys::FPDF_PAGE {
        self.handle.as_ptr()
    }

    /// Page size in PDF points, needed to map bottom-origin annotation rects
    /// into the top-origin render device.
    pub fn size(&self) -> Result<arc_pdf_model::Size> {
        let (width, height) = self._doc.page_size(self.id)?;
        Ok(arc_pdf_model::Size::new(width, height))
    }

    pub fn document_handle(&self) -> sys::FPDF_DOCUMENT {
        self._doc.handle.as_ptr()
    }

    /// Render the whole page into a fresh RGBA raster at `scale`.
    /// `guard` is checked twice by `render_region`, including immediately
    /// before the FPDF call, so whole-page previews get the same cancellation
    /// guarantees as tiles.
    pub fn render_page(&self, scale: f32, guard: &dyn Fn() -> bool) -> Result<Raster> {
        let (width_pt, height_pt) = self._doc.page_size(self.id)?;
        self.render_region(0.0, 0.0, width_pt, height_pt, scale, guard)?
            .ok_or_else(|| EngineError::new("render guard rejected whole-page render"))
    }

    /// Render one page-space rectangle into a fresh RGBA raster.
    ///
    /// `guard` is checked immediately before the FPDF render call, while the
    /// serial PDFium boundary is held. Fast scrolling can enqueue many tiles
    /// that are already outside the viewport by the time they reach the head
    /// of the queue; the guard lets callers drop that work before it reaches
    /// PDFium. Returning `false` produces `Ok(None)`.
    pub fn render_region(
        &self,
        x_pt: f32,
        y_pt: f32,
        width_pt: f32,
        height_pt: f32,
        scale: f32,
        guard: &dyn Fn() -> bool,
    ) -> Result<Option<Raster>> {
        log::debug!(
            "[Render] page: {} scale: {} rect: ({:.1}, {:.1}, {:.1}, {:.1})",
            self.id.0,
            scale,
            x_pt,
            y_pt,
            width_pt,
            height_pt
        );
        if !guard() {
            log::debug!(
                "[Render] skipped by guard before bitmap page: {} rect: ({:.1}, {:.1}, {:.1}, {:.1})",
                self.id.0, x_pt, y_pt, width_pt, height_pt
            );
            return Ok(None);
        }
        let width = (width_pt * scale).ceil() as usize;
        let height = (height_pt * scale).ceil() as usize;
        if width == 0 || height == 0 {
            return Err(EngineError::new("empty render target"));
        }

        let mut pixels = vec![0u8; width * height * 4];
        let stride = (width * 4) as std::os::raw::c_int;
        let bitmap = serial::with_pdfium(|| unsafe {
            sys::FPDFBitmap_CreateEx(
                width as std::os::raw::c_int,
                height as std::os::raw::c_int,
                sys::FPDFBitmap_BGRA as std::os::raw::c_int,
                pixels.as_mut_ptr() as *mut std::os::raw::c_void,
                stride,
            )
        });
        if bitmap.is_null() {
            return Err(EngineError::new("FPDFBitmap_CreateEx failed"));
        }
        let _bitmap_guard = BitmapGuard(bitmap);

        // Opaque white paper, matching PDF page semantics.
        // Diagnostic colour temporarily disabled; swap these two lines when
        // tile coverage needs to be inspected again.
        let background: u64 = 0xFFFF_FFFF;
        // let background = region_background_color(self.id.0, x_pt, y_pt, scale);
        serial::with_pdfium(|| unsafe {
            sys::FPDFBitmap_FillRect(
                bitmap,
                0,
                0,
                width as std::os::raw::c_int,
                height as std::os::raw::c_int,
                background as sys::FPDF_DWORD,
            );
        });
        let matrix = sys::FS_MATRIX {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: scale,
            e: -x_pt * scale,
            f: -y_pt * scale,
        };
        let clip = sys::FS_RECTF {
            left: 0.0,
            top: 0.0,
            right: width as f32,
            bottom: height as f32,
        };
        if !guard() {
            log::debug!(
                "[Render] skipped by guard before FPDF page: {} rect: ({:.1}, {:.1}, {:.1}, {:.1})",
                self.id.0,
                x_pt,
                y_pt,
                width_pt,
                height_pt
            );
            return Ok(None);
        }
        log::debug!(
            "[Render] FPDF page: {} scale: {} rect: ({:.1}, {:.1}, {:.1}, {:.1}) bitmap: {}x{}",
            self.id.0,
            scale,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
            width,
            height
        );
        serial::with_pdfium(|| unsafe {
            sys::FPDF_RenderPageBitmapWithMatrix(
                bitmap,
                self.handle.as_ptr(),
                &matrix,
                &clip,
                sys::FPDF_REVERSE_BYTE_ORDER as std::os::raw::c_int,
            );
        });
        for chunk in pixels.as_chunks_mut::<4>().0 {
            chunk.swap(0, 2);
        }
        log::debug!(
            "[Render] done page: {} rect: ({:.1}, {:.1}, {:.1}, {:.1}) raster: {}x{}",
            self.id.0,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
            width,
            height
        );
        Ok(Some(Raster {
            width,
            height,
            stride,
            pixels,
        }))
    }

    /// Read annotations as owned snapshots (matching ArcPDFKit's cached view).
    pub fn annotations(&self) -> Vec<crate::Annotation<'_>> {
        crate::serial::with_pdfium(|| {
            let count =
                unsafe { sys::FPDFPage_GetAnnotCount(self.handle.as_ptr()) }.max(0) as usize;
            (0..count)
                .filter_map(|index| {
                    let handle =
                        unsafe { sys::FPDFPage_GetAnnot(self.handle.as_ptr(), index as i32) };
                    std::ptr::NonNull::new(handle).map(crate::Annotation::load)
                })
                .collect()
        })
    }

    /// Borrowed views of all page objects.
    pub fn objects(&self) -> Vec<crate::PageObject<'_>> {
        crate::serial::with_pdfium(|| {
            let count = unsafe { sys::FPDFPage_CountObjects(self.handle.as_ptr()) }.max(0) as usize;
            (0..count)
                .filter_map(|index| {
                    let handle =
                        unsafe { sys::FPDFPage_GetObject(self.handle.as_ptr(), index as i32) };
                    std::ptr::NonNull::new(handle).map(crate::PageObject::load)
                })
                .collect()
        })
    }

    /// Lazily create a text page for this page, mirroring `Page.textPage`.
    pub fn text_page(&self) -> Result<TextPage<'_>> {
        TextPage::load(self)
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        serial::with_pdfium(|| unsafe { sys::FPDF_ClosePage(self.handle.as_ptr()) })
    }
}
