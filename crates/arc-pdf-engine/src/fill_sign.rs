//! Fill & Sign content creation, mirroring ArcPDFKit's kernel mapping:
//! Text/Date use `FPDF_CreateFreeTextAnnot`, Check/Cross/Signature/Stamp use
//! `FPDF_CreateTextStampAnnot` with a private `/Name`, and a drawn signature
//! reuses the reversible Ink annotation path.

use super::{annotation::Annotation, annotation_edit, serial, wide, EngineError, Page, Result};
use arc_pdf_core::{AnnotationEdit, FillSignEdit, FillSignTool};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use image::{ImageFormat, RgbaImage};
use std::ffi::c_void;
use std::io::Cursor;
use std::os::raw::{c_int, c_ulong};
use std::ptr::NonNull;

/// Create one Fill & Sign block and return its index on the page.
pub fn create_fill_sign(page: &Page<'_>, edit: &FillSignEdit) -> Result<usize> {
    // Image-backed blocks (Swift `.image` / image signatures) are stamp
    // annotations whose AP is the embedded RGBA image, not text.
    if let Some(bytes) = edit.image_bytes.as_ref() {
        return create_image_stamp(page, edit, bytes);
    }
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
            | FillSignTool::Stamp
            | FillSignTool::Image => ext::FPDF_CreateTextStampAnnot(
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
    // Swift regenerates the AP from the stored style after creation. Use the
    // subtype-aware dispatcher so FreeText keeps its own AP shape.
    serial::with_pdfium(|| unsafe { ext::FPDFAnnot_GenerateAP(handle.as_ptr()) });
    let index = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnotIndex(page.handle.as_ptr(), sys_handle)
    });
    if index < 0 {
        return Err(EngineError::new("FPDFPage_GetAnnotIndex failed"));
    }
    Ok(index as usize)
}

/// Create a stamp annotation whose appearance is an embedded RGBA image.
/// This is the Swift path used for `.image` blocks and image signatures:
/// `createAnnotAsync(.stamp)` + `embedImage` + `/Name`.
fn create_image_stamp(page: &Page<'_>, edit: &FillSignEdit, bytes: &[u8]) -> Result<usize> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|error| EngineError::new(format!("fill-sign image decode failed: {error}")))?;
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    // `CreateStampAnnotWithImageData2` expects premultiplied alpha.
    let mut premultiplied = Vec::with_capacity(rgba.len());
    for pixel in rgba.pixels() {
        let alpha = pixel[3] as u32;
        premultiplied.push((pixel[0] as u32 * alpha / 255) as u8);
        premultiplied.push((pixel[1] as u32 * alpha / 255) as u8);
        premultiplied.push((pixel[2] as u32 * alpha / 255) as u8);
        premultiplied.push(pixel[3]);
    }
    let rect = pdf_rect(page, edit)?;
    let ext_page = page.handle.as_ptr() as ext::FPDF_PAGE;
    let handle = serial::with_pdfium(|| unsafe {
        ext::FPDF_CreateStampAnnotWithImageData2(
            ext_page,
            width as i32,
            height as i32,
            rect.left,
            rect.bottom,
            rect.right,
            rect.top,
            premultiplied.as_ptr() as *const c_void,
            premultiplied.len() as c_ulong,
        )
    });
    let handle = NonNull::new(handle).ok_or_else(|| {
        EngineError::new("fill-sign image stamp creation failed")
    })?;
    let sys_handle = handle.as_ptr() as *mut sys::fpdf_annotation_t__;
    let annotation = Annotation::load(
        NonNull::new(sys_handle).ok_or_else(|| {
            EngineError::new("fill-sign image stamp handle conversion failed")
        })?,
    );
    annotation
        .set_string_value("Name", edit.tool.annot_name())
        .map_err(|_| EngineError::new("fill-sign image stamp /Name write failed"))?;
    let index = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnotIndex(page.handle.as_ptr(), sys_handle)
    });
    if index < 0 {
        return Err(EngineError::new("FPDFPage_GetAnnotIndex failed"));
    }
    Ok(index as usize)
}

/// Rasterise typed signature text to a transparent PNG using a scratch
/// PDFium document. Mirrors Swift `renderTextSignature(_:fontName:inkColor:)`,
/// which also stores a PNG rather than a live text annotation.
pub fn render_typed_signature(text: &str) -> Result<Vec<u8>> {
    let font_size = 48.0_f32;
    let page_width = ((text.chars().count() as f32 * font_size * 0.62).max(80.0)).min(600.0);
    let page_height = font_size * 1.8;
    serial::with_pdfium(|| unsafe {
        let document = sys::FPDF_CreateNewDocument();
        if document.is_null() {
            return Err(EngineError::new("typed signature: new document failed"));
        }
        let page = sys::FPDFPage_New(document, 0, page_width as f64, page_height as f64);
        if page.is_null() {
            sys::FPDF_CloseDocument(document);
            return Err(EngineError::new("typed signature: new page failed"));
        }
        let rect = ext::FS_RECTF {
            left: 0.0,
            bottom: 0.0,
            right: page_width,
            top: page_height,
        };
        let wide = wide::to_pdfium(text);
        let annot = ext::FPDF_CreateTextStampAnnot(
            page as ext::FPDF_PAGE,
            &rect,
            wide.as_ptr(),
            font_size,
            0,
            0,
            0,
            255,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0.0,
        );
        if annot.is_null() {
            sys::FPDF_ClosePage(page);
            sys::FPDF_CloseDocument(document);
            return Err(EngineError::new("typed signature: stamp creation failed"));
        }
        let (bitmap_width, bitmap_height) = (page_width as c_int, page_height as c_int);
        let bitmap = sys::FPDFBitmap_Create(bitmap_width, bitmap_height, 1);
        if bitmap.is_null() {
            sys::FPDF_ClosePage(page);
            sys::FPDF_CloseDocument(document);
            return Err(EngineError::new("typed signature: bitmap failed"));
        }
        // Transparent background; only the glyphs should survive.
        sys::FPDFBitmap_FillRect(bitmap, 0, 0, bitmap_width, bitmap_height, 0);
        let rendered = ext::FPDFAnnot_RenderToBitmap(
            bitmap as ext::FPDF_BITMAP,
            page as ext::FPDF_PAGE,
            annot,
            std::ptr::null(),
        );
        let mut image = RgbaImage::new(bitmap_width as u32, bitmap_height as u32);
        if rendered != 0 {
            let buffer = sys::FPDFBitmap_GetBuffer(bitmap) as *const u8;
            let stride = sys::FPDFBitmap_GetStride(bitmap) as usize;
            for y in 0..bitmap_height as usize {
                for x in 0..bitmap_width as usize {
                    let offset = y * stride + x * 4;
                    image.put_pixel(
                        x as u32,
                        y as u32,
                        image::Rgba([
                            *buffer.add(offset),
                            *buffer.add(offset + 1),
                            *buffer.add(offset + 2),
                            *buffer.add(offset + 3),
                        ]),
                    );
                }
            }
        }
        sys::FPDFBitmap_Destroy(bitmap);
        sys::FPDF_ClosePage(page);
        sys::FPDF_CloseDocument(document);
        if rendered == 0 {
            return Err(EngineError::new("typed signature: render failed"));
        }
        let mut png = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|error| EngineError::new(format!("typed signature PNG failed: {error}")))?;
        Ok(png)
    })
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
