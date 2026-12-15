//! Watermark write/read/remove wrappers over ArcPDFium extensions.
//!
//! The pure watermark spec lives in `arc_pdf_core::WatermarkDefinition`;
//! this module only translates it into the C ABI and reads envelopes back.
//! Geometry mirrors ArcPDFKit's `WatermarkWriter`: text size and image width
//! are page-relative, grid spacing is continuous, and `tiles = 2` is the
//! kernel sentinel meaning "derive an odd tile count from step".

use super::{serial, wide, EngineError, Page, Result};
use arc_pdf_core::{WatermarkContentType, WatermarkDefinition, WatermarkLayout, WatermarkSourceKind};
use arc_pdfium_ext as ext;
use image::codecs::png::PngEncoder;
use image::imageops::{resize, FilterType};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::ptr;

/// C-side reconstructed watermark envelope.
#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkInfo {
    pub guid: String,
    pub text: String,
    pub font_name: String,
    pub font_size: f32,
    pub rotation_deg: f32,
    pub opacity: f32,
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub tiles_x: i32,
    pub tiles_y: i32,
    pub width_pt: f32,
    pub height_pt: f32,
    pub is_image: bool,
}

/// BGRA pixels produced by a source image or a rasterised PDF first page.
#[derive(Clone, Debug)]
pub struct SourceBitmap {
    pub width: usize,
    pub height: usize,
    pub stride: i32,
    pub bgra: Vec<u8>,
}

/// Add an editable text watermark to a page; returns the Form object number.
pub fn add_text_watermark(page: &Page<'_>, definition: &WatermarkDefinition) -> Result<i32> {
    add_watermark(page, definition)
}

/// Add either a text or image watermark using the macOS geometry rules.
pub fn add_watermark(page: &Page<'_>, definition: &WatermarkDefinition) -> Result<i32> {
    match definition.content_type {
        WatermarkContentType::Text => add_text(page, definition),
        WatermarkContentType::File => add_image(page, definition),
    }
}

fn add_text(page: &Page<'_>, definition: &WatermarkDefinition) -> Result<i32> {
    let text = definition.text.as_deref().unwrap_or("");
    if text.trim().is_empty() {
        return Err(EngineError::new("watermark text is empty"));
    }
    let page_size = page.size()?;
    let font_size = (page_size.width as f64 * 0.08 * definition.scale).max(8.0) as f32;
    let step = font_size * 4.0 * definition.spacing.max(0.1) as f32;
    let (tiles_x, tiles_y) = if definition.layout == WatermarkLayout::Grid {
        (2, 2)
    } else {
        (1, 1)
    };
    let guid = wide::to_pdfium(&definition.id);
    let wide_text = wide::to_pdfium(text);
    let font_name = definition
        .font
        .as_ref()
        .map(|font| font.postscript_name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Helvetica");
    let c_font = CString::new(font_name).map_err(|_| EngineError::new("invalid font name"))?;
    let opacity = definition.opacity.clamp(0.0, 1.0) as f32;
    let color = definition.color.as_ref();
    let red = color.map(|c| c.red.clamp(0.0, 1.0)).unwrap_or(0.0) as f32;
    let green = color.map(|c| c.green.clamp(0.0, 1.0)).unwrap_or(0.0) as f32;
    let blue = color.map(|c| c.blue.clamp(0.0, 1.0)).unwrap_or(0.0) as f32;
    let rotation = definition.rotation as f32;
    let anchor_x = definition.anchor_x as f32;
    let anchor_y = definition.anchor_y as f32;
    let offset_x = definition.offset_x as f32;
    let offset_y = definition.offset_y as f32;
    let on_top = definition.on_top as c_int;

    let obj = if definition.flatten {
        serial::with_pdfium(|| unsafe {
            ext::FPDFPage_AddWatermarkFlat(
                page_handle(page),
                doc_handle(page),
                wide_text.as_ptr(),
                c_font.as_ptr(),
                font_size,
                rotation,
                opacity,
                red,
                green,
                blue,
                tiles_x,
                tiles_y,
                step,
                step,
                anchor_x,
                anchor_y,
                offset_x,
                offset_y,
                0,
                0,
            )
        })
    } else {
        serial::with_pdfium(|| unsafe {
            ext::FPDFPage_AddWatermark(
                page_handle(page),
                doc_handle(page),
                guid.as_ptr(),
                wide_text.as_ptr(),
                c_font.as_ptr(),
                font_size,
                rotation,
                opacity,
                red,
                green,
                blue,
                tiles_x,
                tiles_y,
                step,
                step,
                anchor_x,
                anchor_y,
                offset_x,
                offset_y,
                on_top,
                0,
                0,
            )
        })
    };
    if obj <= 0 {
        return Err(EngineError::new("FPDFPage_AddWatermark failed"));
    }
    Ok(obj)
}

fn add_image(page: &Page<'_>, definition: &WatermarkDefinition) -> Result<i32> {
    let data = definition
        .source_data
        .as_deref()
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| EngineError::new("watermark image data is empty"))?;
    if definition.source_kind == Some(WatermarkSourceKind::Pdf) && !data.starts_with(b"%PDF") {
        return Err(EngineError::new("watermark PDF data is invalid"));
    }
    let source = decode_source(data)?;
    let page_size = page.size()?;
    let width_pt = (page_size.width as f64 * 0.15 * definition.scale).max(8.0) as f32;
    let height_pt = width_pt * (source.height as f32 / source.width as f32);
    let step = width_pt * 4.0 * definition.spacing.max(0.1) as f32;
    let (tiles_x, tiles_y) = if definition.layout == WatermarkLayout::Grid {
        (2, 2)
    } else {
        (1, 1)
    };
    let mut pixels = source.bgra.clone();
    let bitmap = serial::with_pdfium(|| unsafe {
        ext::FPDFBitmap_CreateEx(
            source.width as c_int,
            source.height as c_int,
            ext::FPDFBitmap_BGRA as c_int,
            pixels.as_mut_ptr() as *mut c_void,
            source.stride,
        )
    });
    if bitmap.is_null() {
        return Err(EngineError::new("FPDFBitmap_CreateEx failed for watermark"));
    }
    let guid = wide::to_pdfium(&definition.id);
    let opacity = definition.opacity.clamp(0.0, 1.0) as f32;
    let rotation = definition.rotation as f32;
    let anchor_x = definition.anchor_x as f32;
    let anchor_y = definition.anchor_y as f32;
    let offset_x = definition.offset_x as f32;
    let offset_y = definition.offset_y as f32;
    let on_top = definition.on_top as ext::FPDF_BOOL;
    let obj = serial::with_pdfium(|| unsafe {
        let result = if definition.flatten {
            ext::FPDFPage_AddImageWatermarkFlat(
                page_handle(page),
                doc_handle(page),
                bitmap,
                width_pt,
                height_pt,
                rotation,
                opacity,
                tiles_x,
                tiles_y,
                step,
                step,
                anchor_x,
                anchor_y,
                offset_x,
                offset_y,
            )
        } else {
            ext::FPDFPage_AddImageWatermark(
                page_handle(page),
                doc_handle(page),
                guid.as_ptr(),
                bitmap,
                width_pt,
                height_pt,
                rotation,
                opacity,
                tiles_x,
                tiles_y,
                step,
                step,
                anchor_x,
                anchor_y,
                offset_x,
                offset_y,
                on_top,
            )
        };
        ext::FPDFBitmap_Destroy(bitmap);
        result
    });
    if obj <= 0 {
        return Err(EngineError::new("FPDFPage_AddImageWatermark failed"));
    }
    Ok(obj)
}

fn decode_source(data: &[u8]) -> Result<SourceBitmap> {
    if data.starts_with(b"%PDF") {
        rasterize_pdf(data, 2.0)
    } else {
        let decoded = image::load_from_memory(data)
            .map_err(|error| EngineError::new(format!("decode watermark image failed: {error}")))?;
        let rgba = decoded.to_rgba8();
        let longest = rgba.width().max(rgba.height()) as f64;
        let fitted = if longest > 1024.0 {
            let scale = 1024.0 / longest;
            let target_width = (rgba.width() as f64 * scale).round().max(1.0) as u32;
            let target_height = (rgba.height() as f64 * scale).round().max(1.0) as u32;
            resize(
                &rgba,
                target_width,
                target_height,
                FilterType::Lanczos3,
            )
        } else {
            rgba
        };
        let width = fitted.width() as usize;
        let height = fitted.height() as usize;
        let stride = (width * 4) as c_int;
        let mut bgra = Vec::with_capacity(width * height * 4);
        for pixel in fitted.pixels() {
            bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        Ok(SourceBitmap {
            width,
            height,
            stride,
            bgra,
        })
    }
}

fn rasterize_pdf(data: &[u8], scale: f32) -> Result<SourceBitmap> {
    serial::with_pdfium(|| unsafe {
        let document = ext::FPDF_LoadMemDocument(data.as_ptr() as *const c_void, data.len() as c_int, ptr::null());
        if document.is_null() {
            return Err(EngineError::new("load watermark PDF failed"));
        }
        let result = (|| {
            if ext::FPDF_GetPageCount(document) <= 0 {
                return Err(EngineError::new("watermark PDF has no pages"));
            }
            let page = ext::FPDF_LoadPage(document, 0);
            if page.is_null() {
                return Err(EngineError::new("load watermark PDF page failed"));
            }
            let page_result = (|| {
                let width_pt = ext::FPDF_GetPageWidthF(page).max(1.0);
                let height_pt = ext::FPDF_GetPageHeightF(page).max(1.0);
                let width = (width_pt * scale).ceil() as usize;
                let height = (height_pt * scale).ceil() as usize;
                let stride = (width * 4) as c_int;
                let mut bgra = vec![0xFFu8; width * height * 4];
                let bitmap = ext::FPDFBitmap_CreateEx(
                    width as c_int,
                    height as c_int,
                    ext::FPDFBitmap_BGRA as c_int,
                    bgra.as_mut_ptr() as *mut c_void,
                    stride,
                );
                if bitmap.is_null() {
                    return Err(EngineError::new("FPDFBitmap_CreateEx failed for PDF watermark"));
                }
                ext::FPDFBitmap_FillRect(bitmap, 0, 0, width as c_int, height as c_int, 0xFFFF_FFFF);
                ext::FPDF_RenderPageBitmap(
                    bitmap,
                    page,
                    0,
                    0,
                    width as c_int,
                    height as c_int,
                    0,
                    0,
                );
                ext::FPDFBitmap_Destroy(bitmap);
                Ok(SourceBitmap {
                    width,
                    height,
                    stride,
                    bgra,
                })
            })();
            ext::FPDF_ClosePage(page);
            page_result
        })();
        ext::FPDF_CloseDocument(document);
        result
    })
}

/// Read all watermark envelopes currently on a page.
pub fn watermarks(page: &Page<'_>) -> Vec<WatermarkInfo> {
    serial::with_pdfium(|| {
        let count = unsafe { ext::FPDFPage_GetWatermarkCount(page_handle(page)) }.max(0);
        (0..count)
            .filter_map(|i| {
                let mut raw: ext::FPDFExt_Watermark = unsafe { std::mem::zeroed() };
                let ok = unsafe { ext::FPDFPage_GetWatermarkAt(page_handle(page), i, &mut raw) };
                if ok == 0 {
                    return None;
                }
                let info = WatermarkInfo {
                    guid: c_string(raw.guid),
                    text: c_string(raw.text),
                    font_name: c_string(raw.font_name),
                    font_size: raw.font_size,
                    rotation_deg: raw.rotation_deg,
                    opacity: raw.opacity,
                    red: raw.red,
                    green: raw.green,
                    blue: raw.blue,
                    tiles_x: raw.tiles_x,
                    tiles_y: raw.tiles_y,
                    width_pt: raw.width_pt,
                    height_pt: raw.height_pt,
                    is_image: raw.watermark_type == 1,
                };
                unsafe { ext::FPDFPage_FreeWatermark(&mut raw) };
                Some(info)
            })
            .collect()
    })
}

/// Remove all watermark envelopes from a page.
pub fn remove_watermarks(page: &Page<'_>) -> Result<()> {
    let ok = serial::with_pdfium(|| unsafe { ext::FPDFPage_RemoveWatermark(page_handle(page)) });
    if ok == 0 {
        return Err(EngineError::new("FPDFPage_RemoveWatermark failed"));
    }
    Ok(())
}

/// Remove only the envelope whose GUID matches, preserving other watermarks.
pub fn remove_watermark_by_guid(page: &Page<'_>, guid: &str) -> Result<()> {
    let wide_guid = wide::to_pdfium(guid);
    let ok = serial::with_pdfium(|| unsafe {
        ext::FPDFPage_RemoveWatermarkByGuid(
            page_handle(page),
            doc_handle(page),
            wide_guid.as_ptr(),
        )
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFPage_RemoveWatermarkByGuid failed"));
    }
    Ok(())
}

/// Read the image embedded in a watermark envelope as BGRA pixels.
pub fn watermark_image(page: &Page<'_>, index: i32) -> Result<Option<SourceBitmap>> {
    let mut bitmap: ext::FPDF_BITMAP = ptr::null_mut();
    let ok = serial::with_pdfium(|| unsafe {
        ext::FPDFPage_GetWatermarkImage(page_handle(page), index, &mut bitmap)
    });
    if ok == 0 || bitmap.is_null() {
        return Ok(None);
    }
    let result = serial::with_pdfium(|| unsafe {
        let width = ext::FPDFBitmap_GetWidth(bitmap) as usize;
        let height = ext::FPDFBitmap_GetHeight(bitmap) as usize;
        let stride = ext::FPDFBitmap_GetStride(bitmap);
        let buffer = ext::FPDFBitmap_GetBuffer(bitmap);
        if buffer.is_null() || width == 0 || height == 0 {
            return Ok(None);
        }
        let row_bytes = stride.max(0) as usize;
        let needed = row_bytes.saturating_mul(height);
        let raw = std::slice::from_raw_parts(buffer as *const u8, needed);
        let mut bgra = vec![0u8; width * height * 4];
        for y in 0..height {
            let src = &raw[y * row_bytes..y * row_bytes + width * 4];
            let dst = &mut bgra[y * width * 4..(y + 1) * width * 4];
            dst.copy_from_slice(src);
        }
        Ok(Some(SourceBitmap {
            width,
            height,
            stride: (width * 4) as c_int,
            bgra,
        }))
    });
    serial::with_pdfium(|| unsafe { ext::FPDFBitmap_Destroy(bitmap) });
    result
}

/// Read a watermark image back as PNG bytes for the editable source data.
pub fn watermark_image_png(page: &Page<'_>, index: i32) -> Result<Option<Vec<u8>>> {
    let Some(source) = watermark_image(page, index)? else {
        return Ok(None);
    };
    let mut rgba = RgbaImage::new(source.width as u32, source.height as u32);
    for y in 0..source.height {
        for x in 0..source.width {
            let i = y * source.width * 4 + x * 4;
            rgba.put_pixel(
                x as u32,
                y as u32,
                image::Rgba([source.bgra[i + 2], source.bgra[i + 1], source.bgra[i], source.bgra[i + 3]]),
            );
        }
    }
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(rgba.as_raw(), rgba.width(), rgba.height(), ExtendedColorType::Rgba8)
        .map_err(|error| EngineError::new(format!("encode watermark image failed: {error}")))?;
    Ok(Some(bytes))
}

fn c_string(ptr: *mut c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn page_handle(page: &Page<'_>) -> ext::FPDF_PAGE {
    page.handle.as_ptr() as ext::FPDF_PAGE
}

fn doc_handle(page: &Page<'_>) -> ext::FPDF_DOCUMENT {
    page.document_handle() as ext::FPDF_DOCUMENT
}
