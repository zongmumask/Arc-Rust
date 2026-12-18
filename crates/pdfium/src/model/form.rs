//! Form interaction facade, ported from ArcPDFKit `FormHandler`.
//!
//! All coordinates are PDF user space (y-up); platform event modifiers are
//! supplied by the embedding app as `FWL_EVENTFLAG_*` values. The FormFillInfo
//! callbacks remain an app-side seam and are intentionally not ported.

use crate::{serial, wide, Page};
use arc_pdf_model::Rect;
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::marker::PhantomData;
use std::ptr::NonNull;

/// Send-safe snapshot of an AcroForm widget under a point. `rect` is converted
/// to page-view space (top-left origin) so the UI can place an editor overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct FormFieldInfo {
    pub field_type: i32,
    pub value: String,
    pub rect: Rect,
}

/// Borrowed `FPDF_FORMHANDLE`. The handle belongs to the document.
pub struct FormHandler<'doc> {
    pub(crate) handle: NonNull<sys::fpdf_form_handle_t__>,
    _doc: PhantomData<&'doc ()>,
}

impl<'doc> FormHandler<'doc> {
    pub(crate) fn from_handle(handle: NonNull<sys::fpdf_form_handle_t__>) -> Self {
        Self {
            handle,
            _doc: PhantomData,
        }
    }

    /// -1 means no form field at the point; otherwise an `FPDF_FORMFIELD_*` type.
    pub fn field_type_at(&self, point: (f64, f64), page: &Page<'_>) -> i32 {
        serial::with_pdfium(|| unsafe {
            sys::FPDFPage_HasFormFieldAtPoint(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                point.0,
                point.1,
            )
        })
    }

    pub fn mouse_move(&self, point: (f64, f64), page: &Page<'_>, modifier: i32) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnMouseMove(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                modifier,
                point.0,
                point.1,
            )
        }) != 0
    }

    pub fn focus(&self, point: (f64, f64), page: &Page<'_>, modifier: i32) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnFocus(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                modifier,
                point.0,
                point.1,
            )
        }) != 0
    }

    pub fn left_down(&self, point: (f64, f64), page: &Page<'_>, modifier: i32) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnLButtonDown(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                modifier,
                point.0,
                point.1,
            )
        }) != 0
    }

    pub fn left_up(&self, point: (f64, f64), page: &Page<'_>, modifier: i32) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnLButtonUp(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                modifier,
                point.0,
                point.1,
            )
        }) != 0
    }

    pub fn double_click(&self, point: (f64, f64), page: &Page<'_>, modifier: i32) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnLButtonDoubleClick(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                modifier,
                point.0,
                point.1,
            )
        }) != 0
    }

    pub fn key_down(&self, key_code: i32, modifier: i32, page: &Page<'_>) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnKeyDown(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                key_code,
                modifier,
            )
        }) != 0
    }

    pub fn key_up(&self, key_code: i32, modifier: i32, page: &Page<'_>) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnKeyUp(
                self.handle.as_ptr(),
                page.handle.as_ptr(),
                key_code,
                modifier,
            )
        }) != 0
    }

    pub fn character(&self, ch: i32, modifier: i32, page: &Page<'_>) -> bool {
        serial::with_pdfium(|| unsafe {
            sys::FORM_OnChar(self.handle.as_ptr(), page.handle.as_ptr(), ch, modifier)
        }) != 0
    }

    /// Flush uncommitted field edits before switching tools / closing a page.
    pub fn reset_focus(&self) {
        serial::with_pdfium(|| unsafe { sys::FORM_ForceToKillFocus(self.handle.as_ptr()) });
    }

    /// Current value of the form field at `point` (UTF-16 decoded).
    pub fn field_value_at(&self, point: (f64, f64), page: &Page<'_>) -> Option<String> {
        Some(self.value_of(self.widget_at(point, page)?))
    }

    /// Full widget snapshot for the Fill & Sign editor overlay.
    pub fn field_info_at(&self, point: (f64, f64), page: &Page<'_>) -> Option<FormFieldInfo> {
        let annot = self.widget_at(point, page)?;
        let mut field_type = 0i32;
        serial::with_pdfium(|| unsafe {
            ext::FPDFExt_Annot_GetFieldType(
                annot.as_ptr() as ext::FPDF_ANNOTATION,
                &mut field_type,
            );
        });
        let mut raw = sys::FS_RECTF {
            left: 0.0,
            bottom: 0.0,
            right: 0.0,
            top: 0.0,
        };
        if serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetRect(annot.as_ptr(), &mut raw) }) == 0 {
            return None;
        }
        let height = page.size().ok()?.height;
        Some(FormFieldInfo {
            field_type,
            value: self.value_of(annot),
            rect: Rect::new(
                raw.left,
                height - raw.top,
                raw.right - raw.left,
                raw.top - raw.bottom,
            ),
        })
    }

    /// Write a complete value to the widget at `point` and regenerate its
    /// appearance. Mirrors Swift `setTextFieldValue` (bypasses PWL focus so
    /// non-ASCII values render immediately).
    pub fn set_text_field_value(
        &self,
        point: (f64, f64),
        value: &str,
        page: &Page<'_>,
    ) -> bool {
        let value = wide::to_pdfium(value);
        serial::with_pdfium(|| unsafe {
            ext::FPDF_Form_SetTextFieldValue(
                self.handle.as_ptr() as ext::FPDF_FORMHANDLE,
                page.handle.as_ptr() as ext::FPDF_PAGE,
                point.0,
                point.1,
                value.as_ptr(),
            )
        }) != 0
    }

    fn widget_at(
        &self,
        point: (f64, f64),
        page: &Page<'_>,
    ) -> Option<NonNull<sys::fpdf_annotation_t__>> {
        let p = sys::FS_POINTF {
            x: point.0 as f32,
            y: point.1 as f32,
        };
        let annot = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetFormFieldAtPoint(self.handle.as_ptr(), page.handle.as_ptr(), &p)
        });
        NonNull::new(annot)
    }

    fn value_of(&self, annot: NonNull<sys::fpdf_annotation_t__>) -> String {
        let len = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetFormFieldValue(
                self.handle.as_ptr(),
                annot.as_ptr(),
                std::ptr::null_mut(),
                0,
            )
        });
        let mut units = vec![0u16; len as usize / 2 + 1];
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetFormFieldValue(
                self.handle.as_ptr(),
                annot.as_ptr(),
                units.as_mut_ptr(),
                len,
            );
        });
        while units.last() == Some(&0) {
            units.pop();
        }
        String::from_utf16_lossy(&units)
    }
}
