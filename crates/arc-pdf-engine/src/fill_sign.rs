//! Fill & Sign content creation, mirroring ArcPDFKit's kernel mapping:
//! Text/Date use `FPDF_CreateFreeTextAnnot`, Check/Cross/Signature/Stamp use
//! `FPDF_CreateTextStampAnnot` with a private `/Name`, and a drawn signature
//! reuses the reversible Ink annotation path.

use super::{annotation::Annotation, annotation_edit, serial, wide, EngineError, Page, Result};
use arc_pdf_core::{AnnotationEdit, FillSignEdit, FillSignTool};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::ptr::NonNull;

/// Create one Fill & Sign block and return its index on the page.
pub fn create_fill_sign(page: &Page<'_>, edit: &FillSignEdit) -> Result<usize> {
    if edit.tool == FillSignTool::Signature && !edit.points.is_empty() {
        let ink = AnnotationEdit::ink(
            page.id(),
            edit.points.clone(),
            edit.color,
            1.0,
            2.5,
            false,
        );
        return annotation_edit::create_annotation(page, &ink);
    }

    let pdf_rect = pdf_rect(page, edit)?;
    let ext_page = page.handle.as_ptr() as ext::FPDF_PAGE;
    let text = wide::to_pdfium(&edit.text);
    let (tr, tg, tb) = byte_color(edit.color);
    let handle = serial::with_pdfium(|| unsafe {
        match edit.tool {
            FillSignTool::Text | FillSignTool::Date => ext::FPDF_CreateFreeTextAnnot(
                ext_page,
                &pdf_rect,
                text.as_ptr(),
                edit.font_size,
                tr,
                tg,
                tb,
                255,
                0,
            ),
            FillSignTool::Check
            | FillSignTool::Cross
            | FillSignTool::Signature
            | FillSignTool::Stamp => ext::FPDF_CreateTextStampAnnot(
                ext_page,
                &pdf_rect,
                text.as_ptr(),
                edit.font_size,
                tr,
                tg,
                tb,
                255,
                matches!(edit.tool, FillSignTool::Stamp) as i32,
                255,
                255,
                255,
                160,
                220,
                20,
                20,
                1.0,
            ),
        }
    });
    let handle = NonNull::new(handle).ok_or_else(|| EngineError::new("fill-sign creation failed"))?;
    // The two bindgen crates describe the same C type with distinct Rust
    // nominal structs, so cross the boundary with an explicit pointer cast.
    let sys_handle = handle.as_ptr() as *mut sys::fpdf_annotation_t__;
    let annotation = Annotation::load(
        NonNull::new(sys_handle).ok_or_else(|| EngineError::new("fill-sign handle conversion failed"))?,
    );
    annotation
        .set_string_value("Name", edit.tool.annot_name())
        .map_err(|_| EngineError::new("fill-sign /Name write failed"))?;
    if edit.tool == FillSignTool::Date {
        annotation
            .set_string_value("DateFormat", "yyyy-MM-dd")
            .map_err(|_| EngineError::new("fill-sign /DateFormat write failed"))?;
    }
    serial::with_pdfium(|| unsafe { ext::FPDFAnnot_GenerateTextStampAP(handle.as_ptr()) });
    let index = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnotIndex(page.handle.as_ptr(), sys_handle)
    });
    if index < 0 {
        return Err(EngineError::new("FPDFPage_GetAnnotIndex failed"));
    }
    Ok(index as usize)
}

fn pdf_rect(page: &Page<'_>, edit: &FillSignEdit) -> Result<ext::FS_RECTF> {
    let height = page.size()?.height;
    let origin = edit.rect.origin;
    let size = edit.rect.size;
    Ok(ext::FS_RECTF {
        left: origin.x,
        bottom: height - (origin.y + size.height),
        right: origin.x + size.width,
        top: height - origin.y,
    })
}

fn byte_color(color: (f32, f32, f32)) -> (u32, u32, u32) {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(color.0), byte(color.1), byte(color.2))
}
