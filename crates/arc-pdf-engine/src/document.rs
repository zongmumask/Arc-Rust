//! Rust equivalent of ArcPDFKit's `Document` handle wrapper.

use super::{serial, Bookmark, EngineError, FormHandler, LayerRegistry, Page, Result};
use arc_pdf_core::{ContentGeneration, PageId};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::path::Path;
use std::ptr::NonNull;

/// Owns an `FPDF_DOCUMENT` and the in-memory bytes backing it.
///
/// All FPDF calls in this crate must happen on one thread/serial executor,
/// mirroring ArcPDFKit's process-wide `pdfiumQueue`. The types are `!Send`
/// because the raw handles themselves are not thread-safe.
pub struct Document {
    pub(crate) handle: NonNull<sys::fpdf_document_t__>,
    _bytes: Vec<u8>,
    generation: ContentGeneration,
    /// Minimal form environment: version 2, XFA disabled. The Fill & Sign
    /// bridge uses direct value writes and widget geometry, which do not need
    /// host drawing/timer callbacks.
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

    /// Load a page handle; the returned `Page` borrows this document.
    pub fn page(&self, id: PageId) -> Result<Page<'_>> {
        Page::load(self, id)
    }

    /// Render a whole page. `guard` is evaluated twice inside the engine, the
    /// second time immediately before FPDF_RenderPageBitmapWithMatrix.
    pub fn render_page(
        &self,
        page: PageId,
        scale: f32,
        guard: &dyn Fn() -> bool,
    ) -> Result<super::Raster> {
        self.page(page)?.render_page(scale, guard)
    }

    /// Render a page-space rectangle. `guard` is evaluated twice inside the
    /// engine, the second time immediately before FPDF_RenderPageBitmapWithMatrix.
    pub fn render_region(
        &self,
        page: PageId,
        rect: arc_pdf_core::Rect,
        scale: f32,
        guard: &dyn Fn() -> bool,
    ) -> Result<Option<super::Raster>> {
        self.page(page)?.render_region(
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
            scale,
            guard,
        )
    }

    /// Form interaction facade. Hosts that own a form environment can attach
    /// one handle; `FormHandler` itself never creates or destroys it.
    pub fn form_handler(&self) -> Option<FormHandler<'_>> {
        self.form_handle.map(FormHandler::from_handle)
    }

    /// Load annotation layers (OCGs) from this document.
    pub fn layers(&self) -> LayerRegistry<'_> {
        LayerRegistry::load(self)
    }

    /// Read the PDF outline as an owned tree of bookmark snapshots.
    pub fn bookmarks(&self) -> Vec<Bookmark> {
        Bookmark::tree(self)
    }

    /// Send-safe outline snapshot for a UI actor reply.
    pub fn outline(&self) -> Vec<super::OutlineNode> {
        super::bookmark::outline_snapshot(&self.bookmarks())
    }

    /// Read the "My Bookmarks" group's children into a sendable list.
    pub fn user_bookmarks(&self) -> Vec<super::UserBookmark> {
        super::user_bookmarks::read(self)
    }

    /// Toggle a bookmark on `page`, returning the new bookmarked state.
    pub fn toggle_user_bookmark(&self, page: usize, title: &str, top_y: f32) -> bool {
        super::user_bookmarks::toggle(self, page, title, top_y)
    }

    /// Collect reading-only annotation snapshots across all pages.
    pub fn annotation_snapshots(&self) -> Vec<super::AnnotationSnapshot> {
        let mut result = Vec::new();
        for index in 0..self.page_count() {
            // Read /Annots from the page dictionary first, exactly like
            // Arc-macOS: pages without a displayable subtype must never reach
            // FPDF_LoadPage, which reparses the whole page object graph.
            let subtype_mask = serial::with_pdfium(|| unsafe {
                ext::FPDFDoc_GetAnnotSubtypeMaskForPage(
                    self.handle.as_ptr() as ext::FPDF_DOCUMENT,
                    index as std::os::raw::c_int,
                )
            });
            if subtype_mask == u32::MAX
                || subtype_mask & super::annotation::DISPLAYABLE_ANNOTATION_SUBTYPE_MASK == 0
            {
                continue;
            }
            let id = PageId(index as u32);
            let Ok(page) = self.page(id) else {
                continue;
            };
            for (index, annot) in page.annotations().into_iter().enumerate() {
                // Keep the original page-annotation index for edit lookups,
                // but only expose the subtypes the list is designed to show.
                if !annot.subtype.is_listed() {
                    continue;
                }
                let state = super::annotation_state_at(&page, index);
                let title = state
                    .as_ref()
                    .map(|state| state.title.clone())
                    .unwrap_or_else(|| annot.string_value("T").unwrap_or_default());
                let contents = state
                    .as_ref()
                    .map(|state| state.contents.clone())
                    .unwrap_or_else(|| annot.string_value("Contents").unwrap_or_default());
                let pdf_date = annot.string_value("M").unwrap_or_default();
                let markup_text = annot.markup_text(&page);
                let shape_type = state
                    .as_ref()
                    .map(|state| state.shape_type.clone())
                    .unwrap_or_default();
                let resolved_shape_type = match shape_type.to_ascii_lowercase().as_str() {
                    "circle" | "rectangle" | "line" | "arrow" => {
                        shape_type.to_ascii_lowercase()
                    }
                    _ => match annot.subtype {
                        super::AnnotationSubtype::Square => "rectangle".into(),
                        super::AnnotationSubtype::Circle => "circle".into(),
                        super::AnnotationSubtype::Line if annot.has_arrowhead() => "arrow".into(),
                        super::AnnotationSubtype::Line => "line".into(),
                        _ => "rectangle".into(),
                    },
                };
                result.push(super::AnnotationSnapshot {
                    page: id,
                    index,
                    subtype: annot.subtype,
                    rect: annot.rect,
                    title,
                    contents,
                    pdf_date,
                    markup_text,
                    color: state.as_ref().map_or((0.0, 0.0, 0.0), |state| state.color),
                    alpha: state.as_ref().map_or(1.0, |state| state.alpha),
                    fill_color: state.as_ref().and_then(|state| state.fill_color),
                    fill_alpha: state.as_ref().map_or(1.0, |state| state.fill_alpha),
                    border_width: state.as_ref().map_or(1.0, |state| state.border_width),
                    name: state
                        .as_ref()
                        .map(|state| state.name.clone())
                        .unwrap_or_default(),
                    date_format: state
                        .as_ref()
                        .map(|state| state.date_format.clone())
                        .unwrap_or_default(),
                    quads: state
                        .as_ref()
                        .map(|state| state.quads.clone())
                        .unwrap_or_default(),
                    shape_type,
                    resolved_shape_type,
                });
            }
        }
        result
    }

    /// Search one page for `needle`, returning sendable hits with snippets.
    pub fn search_page(&self, page: PageId, needle: &str) -> Result<Vec<super::TextSearchHit>> {
        let page_handle = self.page(page)?;
        let text = page_handle.text_page()?;
        Ok(text
            .find(needle)
            .into_iter()
            .map(|hit| {
                let snippet = text
                    .text(hit.start, hit.count.min(hit.count + 64))
                    .unwrap_or_default();
                super::TextSearchHit {
                    page,
                    start: hit.start,
                    count: hit.count,
                    rect: hit.rect,
                    snippet,
                }
            })
            .collect())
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
