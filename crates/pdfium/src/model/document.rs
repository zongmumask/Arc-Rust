use crate::{serial, Bookmark, EngineError, FormHandler, LayerRegistry, Page, Result};
use arc_pdf_model::{ContentGeneration, PageId};
use arc_pdfium_sys as sys;
use std::path::Path;
use std::ptr::NonNull;

pub struct Document {
    pub(crate) handle: NonNull<sys::fpdf_document_t__>,
    _bytes: Vec<u8>,
    generation: ContentGeneration,
    form_info: Option<Box<sys::FPDF_FORMFILLINFO>>,
    form_handle: Option<NonNull<sys::fpdf_form_handle_t__>>,
    _not_send: std::marker::PhantomData<*const ()>,
}

pub(crate) fn open(path: &Path) -> Result<Document> {
    let bytes =
        std::fs::read(path).map_err(|e| EngineError::new(format!("read PDF failed: {e}")))?;
    let handle = serial::with_pdfium(|| unsafe {
        sys::FPDF_LoadMemDocument(
            bytes.as_ptr() as *const std::os::raw::c_void,
            bytes.len() as std::os::raw::c_int,
            std::ptr::null(),
        )
    });
    let handle =
        NonNull::new(handle).ok_or_else(|| EngineError::new("FPDF_LoadMemDocument failed"))?;
    let mut form_info = Box::new(unsafe { std::mem::zeroed::<sys::FPDF_FORMFILLINFO>() });
    form_info.version = 2;
    form_info.xfa_disabled = 1;
    let raw_form = serial::with_pdfium(|| unsafe {
        sys::FPDFDOC_InitFormFillEnvironment(handle.as_ptr(), &mut *form_info)
    });
    Ok(Document {
        handle,
        _bytes: bytes,
        generation: ContentGeneration::default(),
        form_handle: NonNull::new(raw_form),
        form_info: Some(form_info),
        _not_send: std::marker::PhantomData,
    })
}

impl Document {
    pub fn generation(&self) -> ContentGeneration {
        self.generation
    }

    pub fn handle(&self) -> sys::FPDF_DOCUMENT {
        self.handle.as_ptr()
    }

    pub fn page_count(&self) -> usize {
        serial::with_pdfium(|| unsafe { sys::FPDF_GetPageCount(self.handle.as_ptr()) as usize })
    }

    pub fn page_size(&self, page: PageId) -> Result<(f32, f32)> {
        let mut width = 0.0f64;
        let mut height = 0.0f64;
        let ok = serial::with_pdfium(|| unsafe {
            sys::FPDF_GetPageSizeByIndex(
                self.handle.as_ptr(),
                page.0 as std::os::raw::c_int,
                &mut width,
                &mut height,
            )
        });
        if ok == 0 {
            return Err(EngineError::new(format!(
                "page size failed for page {}",
                page.0
            )));
        }
        Ok((width as f32, height as f32))
    }

    pub fn page(&self, id: PageId) -> Result<Page<'_>> {
        Page::load(self, id)
    }

    pub fn render_page(
        &self,
        page: PageId,
        scale: f32,
        guard: &dyn Fn() -> bool,
    ) -> Result<crate::Raster> {
        self.page(page)?.render_page(scale, guard)
    }

    pub fn render_region(
        &self,
        page: PageId,
        rect: arc_pdf_model::Rect,
        scale: f32,
        guard: &dyn Fn() -> bool,
    ) -> Result<Option<crate::Raster>> {
        self.page(page)?.render_region(
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
            scale,
            guard,
        )
    }

    pub fn form_handler(&self) -> Option<FormHandler<'_>> {
        self.form_handle.map(FormHandler::from_handle)
    }

    pub fn layers(&self) -> LayerRegistry<'_> {
        LayerRegistry::load(self)
    }

    pub fn bookmarks(&self) -> Vec<Bookmark> {
        Bookmark::tree(self)
    }

    pub fn outline(&self) -> Vec<crate::OutlineNode> {
        crate::bookmark::outline_snapshot(&self.bookmarks())
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Some(handle) = self.form_handle.take() {
            serial::with_pdfium(|| unsafe {
                sys::FPDFDOC_ExitFormFillEnvironment(handle.as_ptr())
            });
        }
        self.form_info = None;
        serial::with_pdfium(|| unsafe { sys::FPDF_CloseDocument(self.handle.as_ptr()) })
    }
}
