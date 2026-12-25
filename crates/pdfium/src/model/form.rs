use crate::{serial, wide, Annotation, Page};
use arc_pdf_model::Rect;
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::marker::PhantomData;
use std::ptr::NonNull;

#[derive(Clone, Debug, PartialEq)]
pub struct FormFieldInfo {
    pub field_type: i32,
    pub value: String,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormWidgetInfo {
    pub name: String,
    pub field_type: i32,
    pub flags: i32,
    pub value: String,
    pub rect: Rect,
}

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

    pub fn reset_focus(&self) {
        serial::with_pdfium(|| unsafe { sys::FORM_ForceToKillFocus(self.handle.as_ptr()) });
    }

    pub fn field_value_at(&self, point: (f64, f64), page: &Page<'_>) -> Option<String> {
        Some(self.value_of(self.widget_at(point, page)?))
    }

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
        if serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetRect(annot.as_ptr(), &mut raw) }) == 0
        {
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

    pub fn widgets_on_page(&self, page: &Page<'_>) -> Vec<FormWidgetInfo> {
        let count = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_GetAnnotCount(page.handle.as_ptr())
        });
        let height = match page.size() {
            Ok(size) => size.height,
            Err(_) => return Vec::new(),
        };
        let mut widgets = Vec::new();
        for index in 0..count.max(0) {
            let annot = serial::with_pdfium(|| unsafe {
                sys::FPDFPage_GetAnnot(page.handle.as_ptr(), index)
            });
            let Some(annot) = NonNull::new(annot) else {
                continue;
            };
            let subtype = serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetSubtype(annot.as_ptr())
            });
            if subtype != 20 {
                serial::with_pdfium(|| unsafe { sys::FPDFPage_CloseAnnot(annot.as_ptr()) });
                continue;
            }
            let mut raw = sys::FS_RECTF {
                left: 0.0,
                bottom: 0.0,
                right: 0.0,
                top: 0.0,
            };
            let rect_ok = serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetRect(annot.as_ptr(), &mut raw)
            }) != 0;
            if !rect_ok {
                serial::with_pdfium(|| unsafe { sys::FPDFPage_CloseAnnot(annot.as_ptr()) });
                continue;
            }
            let field_type = serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetFormFieldType(self.handle.as_ptr(), annot.as_ptr())
            });
            let flags = serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetFormFieldFlags(self.handle.as_ptr(), annot.as_ptr())
            });
            let name = self.name_of(annot);
            let value = self.value_of(annot);
            serial::with_pdfium(|| unsafe { sys::FPDFPage_CloseAnnot(annot.as_ptr()) });
            widgets.push(FormWidgetInfo {
                name,
                field_type,
                flags,
                value,
                rect: Rect::new(
                    raw.left,
                    height - raw.top,
                    raw.right - raw.left,
                    raw.top - raw.bottom,
                ),
            });
        }
        widgets
    }

    fn name_of(&self, annot: NonNull<sys::fpdf_annotation_t__>) -> String {
        let len = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetFormFieldName(
                self.handle.as_ptr(),
                annot.as_ptr(),
                std::ptr::null_mut(),
                0,
            )
        });
        let mut units = vec![0u16; len as usize / 2 + 1];
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetFormFieldName(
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

    pub fn set_text_field_value(&self, point: (f64, f64), value: &str, page: &Page<'_>) -> bool {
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

    /// Renders one widget's appearance (`FPDF_Widget_RenderToBitmap`), matching
    /// macOS `AnnotationRenderer.renderWidget`: the bitmap covers `/Rect` with
    /// `content_offset = (0, 0)`, and includes the form highlight background.
    pub fn render_widget_appearance(
        &self,
        page: &Page<'_>,
        annotation: &Annotation<'_>,
        scale: f32,
    ) -> crate::Result<crate::AnnotationAppearance> {
        use crate::{BitmapGuard, EngineError};
        use std::os::raw::c_void;

        if !scale.is_finite() || scale <= 0.0 {
            return Err(EngineError::new("widget render scale must be positive"));
        }
        let rect = annotation.rect;
        let width = (rect.size.width * scale).ceil() as usize;
        let height = (rect.size.height * scale).ceil() as usize;
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(EngineError::new("invalid widget bitmap size"));
        }
        let stride = (width * 4) as std::os::raw::c_int;
        let mut pixels = vec![0u8; width * height * 4];
        let bitmap = serial::with_pdfium(|| unsafe {
            sys::FPDFBitmap_CreateEx(
                width as std::os::raw::c_int,
                height as std::os::raw::c_int,
                sys::FPDFBitmap_BGRA as std::os::raw::c_int,
                pixels.as_mut_ptr() as *mut c_void,
                stride,
            )
        });
        if bitmap.is_null() {
            return Err(EngineError::new("FPDFBitmap_CreateEx failed for widget"));
        }
        let _guard = BitmapGuard(bitmap);
        serial::with_pdfium(|| unsafe {
            sys::FPDFBitmap_FillRect(
                bitmap,
                0,
                0,
                width as std::os::raw::c_int,
                height as std::os::raw::c_int,
                0,
            );
        });
        let matrix = ext::FS_MATRIX {
            a: scale,
            b: 0.0,
            c: 0.0,
            d: -scale,
            e: -rect.origin.x * scale,
            f: (rect.origin.y + rect.size.height) * scale,
        };
        let clip = ext::FS_RECTF {
            left: 0.0,
            top: 0.0,
            right: width as f32,
            bottom: height as f32,
        };
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDF_Widget_RenderToBitmap(
                self.handle.as_ptr() as ext::FPDF_FORMHANDLE,
                bitmap as ext::FPDF_BITMAP,
                page.handle.as_ptr() as ext::FPDF_PAGE,
                annotation.handle.as_ptr() as ext::FPDF_ANNOTATION,
                &matrix,
                &clip,
                ext::FPDF_NO_CATCH as std::os::raw::c_int,
            )
        });
        if ok == 0 {
            return Err(EngineError::new("FPDF_Widget_RenderToBitmap failed"));
        }
        Ok(crate::AnnotationAppearance {
            raster: crate::Raster {
                width,
                height,
                stride,
                pixels,
            },
            content_offset: (0.0, 0.0),
            image_size: (rect.size.width, rect.size.height),
        })
    }
}
