//! L2 text editing: extraction and write-back of a page's text objects.
//!
//! Mirrors ArcPDFKit's `ParagraphDataModel`/`CharacterInfo` contract using the
//! architecture in `Arc-macOS/docs/text/text-reflow-architecture.md`:
//!
//! - raw `charCode` is the primary key (write-back bypasses Unicode reverse
//!   lookup, preserving ligatures such as `ﬁ`);
//! - semantic text comes from `FPDFTextObj_GetCharUnicodeString` so a single
//!   glyph can map to several Unicode characters;
//! - the resulting `TextModel` keeps characters and objects order-isomorphic.
//!
//! All PDFium calls go through `serial::with_pdfium`; no handle is stored in
//! the snapshot, so it can cross the actor boundary for undo replay.

use super::{serial, EngineError, Result};
use arc_pdf_core::{
    CharacterInfo, GlyphInfo, PageId, Rect, SemanticTextSource, TextModel, TextRun, Vec2,
};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;

/// Extract a page's text objects as an immutable `TextModel` in object order.
/// Object order is the canonical reading order for the model; the historical
/// Swift undo bug came from trusting an unordered `Set` here.
pub fn extract_text_model(page: &super::Page<'_>) -> Result<TextModel> {
    let objects = page.objects();
    let mut runs = Vec::new();
    for object in objects {
        if object.object_type() != sys::FPDF_PAGEOBJ_TEXT as i32 {
            continue;
        }
        let handle = object.handle.as_ptr();
        let (char_count, items) = serial::with_pdfium(|| unsafe {
            let count = ext::FPDFTextObj_CountChars(handle as ext::FPDF_PAGEOBJECT).max(0) as usize;
            // Items include kerning markers; map each item index to its char
            // index so kerning lands on the preceding glyph.
            let item_count = ext::FPDFTextObj_GetItemCount(handle as ext::FPDF_PAGEOBJECT).max(0) as usize;
            let mut items = Vec::with_capacity(item_count);
            for index in 0..item_count {
                let mut char_code = 0u32;
                let mut kerning = 0.0f32;
                if ext::FPDFTextObj_GetItemInfo(handle as ext::FPDF_PAGEOBJECT, index as i32, &mut char_code, &mut kerning)
                    != 0
                {
                    items.push((char_code, kerning));
                }
            }
            (count, items)
        });
        if char_count == 0 {
            continue;
        }
        let mut font_size = 0.0f32;
        serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_GetFontSize(handle as ext::FPDF_PAGEOBJECT, &mut font_size);
        });
        let font_name = font_name_of(handle as ext::FPDF_PAGEOBJECT);
        let matrix = object.matrix();
        let char_spacing = serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_GetCharSpacing(handle as ext::FPDF_PAGEOBJECT)
        });
        let word_spacing = serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_GetWordSpacing(handle as ext::FPDF_PAGEOBJECT)
        });
        let mut glyphs: Vec<GlyphInfo> = Vec::with_capacity(char_count);
        let mut char_index = 0usize;
        for (code, kerning) in &items {
            // kInvalidCharCode marks a TJ kerning adjustment, not a glyph.
            if *code == u32::MAX {
                if let Some(previous) = glyphs.last_mut() {
                    previous.kerning_after += *kerning;
                }
                continue;
            }
            if char_index >= char_count {
                break;
            }
            let index = char_index;
            char_index += 1;
            let semantic = semantic_string_of(handle as ext::FPDF_PAGEOBJECT, index);
            let mut origin_x = 0.0f64;
            let mut origin_y = 0.0f64;
            let mut char_code = 0u32;
            let ok = serial::with_pdfium(|| unsafe {
                ext::FPDFTextObj_GetCharInfo(
                    handle as ext::FPDF_PAGEOBJECT,
                    index as i32,
                    &mut char_code,
                    &mut origin_x,
                    &mut origin_y,
                )
            });
            if ok == 0 {
                char_code = *code;
            }
            let rect = rect_of(handle as ext::FPDF_PAGEOBJECT, index);
            glyphs.push(GlyphInfo {
                char_code,
                semantic_text: semantic,
                semantic_source: SemanticTextSource::UnicodeMapping,
                semantic_span_id: None,
                semantic_span_index: 0,
                semantic_span_glyph_count: 1,
                origin: Vec2::new(origin_x as f32, origin_y as f32),
                advance: rect.size.width,
                rect,
                kerning_after: *kerning,
                is_hard_line_break: false,
                is_soft_line_break: false,
            });
        }
        // Some objects report chars but no item entries; fall back to a
        // straightforward char-code walk so the model is never silently empty.
        if glyphs.is_empty() {
            for index in 0..char_count {
                let mut char_code = 0u32;
                let mut origin_x = 0.0f64;
                let mut origin_y = 0.0f64;
                let ok = serial::with_pdfium(|| unsafe {
                    ext::FPDFTextObj_GetCharInfo(
                        handle as ext::FPDF_PAGEOBJECT,
                        index as i32,
                        &mut char_code,
                        &mut origin_x,
                        &mut origin_y,
                    )
                });
                if ok == 0 {
                    continue;
                }
                let rect = rect_of(handle as ext::FPDF_PAGEOBJECT, index);
                glyphs.push(GlyphInfo {
                    char_code,
                    semantic_text: semantic_string_of(handle as ext::FPDF_PAGEOBJECT, index),
                    semantic_source: SemanticTextSource::UnicodeMapping,
                    semantic_span_id: None,
                    semantic_span_index: 0,
                    semantic_span_glyph_count: 1,
                    origin: Vec2::new(origin_x as f32, origin_y as f32),
                    advance: rect.size.width,
                    rect,
                    kerning_after: 0.0,
                    is_hard_line_break: false,
                    is_soft_line_break: false,
                });
            }
        }
        runs.push(TextRun {
            font_name,
            font_size,
            matrix_e: matrix.e,
            matrix_f: matrix.f,
            char_spacing,
            word_spacing,
            glyphs,
        });
    }
    let model = TextModel::from_runs(page.id(), runs);
    debug_assert!(
        model.is_order_isomorphic(),
        "extracted text model must be order-isomorphic"
    );
    Ok(model)
}

/// One editable paragraph detected from page objects. `rect` is converted to
/// top-left page space for the reader overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct ParagraphSnapshot {
    pub page: arc_pdf_core::PageId,
    pub start: usize,
    pub end: usize,
    pub rect: Rect,
    /// Character boxes in top-left page space, in reading order.
    pub char_rects: Vec<Rect>,
    pub text: String,
}

#[derive(Clone, Copy)]
struct ParagraphObjectInfo {
    handle: ext::FPDF_PAGEOBJECT,
    bounds: Rect,
    baseline: f32,
    x: f32,
    font_size: f32,
    char_count: usize,
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let left = a.origin.x.min(b.origin.x);
    let top = a.origin.y.min(b.origin.y);
    let right = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let bottom = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    Rect::new(left, top, right - left, bottom - top)
}

fn expanded_rect(rect: Rect, margin: f32) -> Rect {
    Rect::new(
        rect.origin.x - margin,
        rect.origin.y - margin,
        rect.size.width + margin * 2.0,
        rect.size.height + margin * 2.0,
    )
}

fn rect_contains(rect: Rect, point: Vec2) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}

fn paragraph_geometry(
    group: &[usize],
    infos: &[ParagraphObjectInfo],
) -> (Rect, Vec<Rect>) {
    let mut bounds = Rect::default();
    let mut char_rects = Vec::new();
    for &index in group {
        let info = &infos[index];
        for char_index in 0..info.char_count {
            let rect = rect_of(info.handle, char_index);
            if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
                continue;
            }
            char_rects.push(rect);
            bounds = if char_rects.len() == 1 {
                rect
            } else {
                union_rect(bounds, rect)
            };
        }
    }
    if char_rects.is_empty() {
        let mut first = true;
        for &index in group {
            let info = &infos[index];
            let rect = Rect::new(
                info.x,
                info.baseline,
                info.bounds.size.width,
                info.bounds.size.height,
            );
            char_rects.push(rect);
            bounds = if first { rect } else { union_rect(bounds, rect) };
            first = false;
        }
    }
    (bounds, char_rects)
}

/// Direct port of Swift `ParagraphDetector.detectParagraphs`: group every
/// text object into paragraphs in reading order. Geometry is returned in the
/// reader's top-left page space; PDFium geometry is bottom-left.
pub fn paragraphs_in(page: &super::Page<'_>) -> Result<Vec<ParagraphSnapshot>> {
    let page_height = page.size()?.height;
    let objects = page.objects();
    let mut infos = Vec::with_capacity(objects.len());

    for object in &objects {
        if object.object_type() != sys::FPDF_PAGEOBJ_TEXT as i32 {
            continue;
        }
        let Some(bounds) = object.bounds() else {
            continue;
        };
        let matrix = object.matrix();
        let handle = object.handle.as_ptr() as ext::FPDF_PAGEOBJECT;
        let mut font_size = 0.0f32;
        serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_GetFontSize(handle, &mut font_size);
        });
        let scale_y = (matrix.b * matrix.b + matrix.d * matrix.d).sqrt();
        let char_count = serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_CountChars(handle).max(0) as usize
        });
        infos.push(ParagraphObjectInfo {
            handle,
            bounds,
            baseline: matrix.f,
            x: matrix.e,
            font_size: font_size * scale_y,
            char_count,
        });
    }
    if infos.is_empty() {
        return Ok(Vec::new());
    }

    infos.sort_by(|a, b| {
        let tolerance = a.font_size.min(b.font_size) * 0.35;
        if (a.baseline - b.baseline).abs() < tolerance {
            a.x.total_cmp(&b.x)
        } else {
            b.baseline.total_cmp(&a.baseline)
        }
    });

    let mut assigned = vec![false; infos.len()];
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for seed in 0..infos.len() {
        if assigned[seed] {
            continue;
        }
        assigned[seed] = true;
        let mut stack = vec![seed];
        let mut group = Vec::new();
        while let Some(index) = stack.pop() {
            group.push(index);
            let bounds = expanded_rect(infos[index].bounds, infos[index].font_size * 0.5);
            for other in 0..infos.len() {
                if assigned[other] {
                    continue;
                }
                let other_bounds =
                    expanded_rect(infos[other].bounds, infos[other].font_size * 0.5);
                if bounds.intersects(other_bounds) {
                    assigned[other] = true;
                    stack.push(other);
                }
            }
        }
        group.sort_by_key(|&index| index);
        groups.push(group);
    }

    let mut paragraphs = Vec::with_capacity(groups.len());
    for group in groups {
        let (bounds, pdf_char_rects) = paragraph_geometry(&group, &infos);
        let rect = Rect::new(
            bounds.origin.x,
            page_height - bounds.origin.y - bounds.size.height,
            bounds.size.width,
            bounds.size.height,
        );
        let char_rects = pdf_char_rects
            .into_iter()
            .map(|char_rect| {
                Rect::new(
                    char_rect.origin.x,
                    page_height - char_rect.origin.y - char_rect.size.height,
                    char_rect.size.width,
                    char_rect.size.height,
                )
            })
            .collect();

        let mut start = None;
        let mut end = 0usize;
        let mut cursor = 0usize;
        let mut text = String::new();
        for (index, info) in infos.iter().enumerate() {
            if group.contains(&index) {
                if start.is_none() {
                    start = Some(cursor);
                }
                for char_index in 0..info.char_count {
                    text.push_str(&semantic_string_of(info.handle, char_index));
                }
                cursor += info.char_count;
                end = cursor;
            } else {
                cursor += info.char_count;
            }
        }
        paragraphs.push(ParagraphSnapshot {
            page: page.id(),
            start: start.unwrap_or(0),
            end,
            rect,
            char_rects,
            text,
        });
    }
    Ok(paragraphs)
}

/// Editable paragraph containing a top-left page point. Kept as the single
/// hit-test entry used by the text tool; `paragraphs_in` supplies the full
/// per-page element cache.
pub fn paragraph_at(page: &super::Page<'_>, point: Vec2) -> Result<Option<ParagraphSnapshot>> {
    Ok(paragraphs_in(page)?
        .into_iter()
        .find(|paragraph| rect_contains(paragraph.rect, point)))
}

/// Direct port of Swift `ParagraphDataModel.getCursorIndex(at:)`. Returns a
/// **paragraph-local** caret index in `0..=char_rects.len()`, matching the
/// index space of `ParagraphSnapshot::char_rects`. `point` is in the reader's
/// top-left page space (the same space as `char_rects`).
pub fn paragraph_caret_at(paragraph: &ParagraphSnapshot, point: Vec2) -> usize {
    let mut closest_index = 0usize;
    let mut closest_distance = f32::INFINITY;
    for (index, rect) in paragraph.char_rects.iter().enumerate() {
        let mid_x = rect.origin.x + rect.size.width * 0.5;
        if rect_contains(*rect, point) {
            // Inside a glyph box: left half snaps before, right half snaps after.
            return if point.x < mid_x { index } else { index + 1 };
        }
        let mid_y = rect.origin.y + rect.size.height * 0.5;
        let dx = point.x - mid_x;
        let dy = point.y - mid_y;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance < closest_distance {
            closest_distance = distance;
            closest_index = index;
        }
    }
    if closest_distance != f32::INFINITY {
        if let Some(rect) = paragraph.char_rects.get(closest_index) {
            let mid_x = rect.origin.x + rect.size.width * 0.5;
            return if point.x < mid_x {
                closest_index
            } else {
                (closest_index + 1).min(paragraph.char_rects.len())
            };
        }
    }
    paragraph.char_rects.len()
}

fn semantic_unicode(character: &CharacterInfo) -> Option<u32> {
    let unicode = character.semantic_text.chars().next()? as u32;
    (unicode != 0 && unicode <= 0xFFFF).then_some(unicode)
}

fn invalid_charcode(code: u32) -> bool {
    // PDFium's ToUnicode reverse lookup returns 0 on a miss even though the
    // extension header documents 0xFFFFFFFF as the invalid sentinel.
    code == 0 || code == u32::MAX
}

/// Mirror Swift `String.withoutSubsetPrefix`: inherited font family is tried
/// before the CJK system fallback when extending a subset font.
fn preferred_system_font_name(handle: ext::FPDF_PAGEOBJECT) -> Option<String> {
    use std::ffi::CStr;
    use std::os::raw::c_char;

    let font = serial::with_pdfium(|| unsafe { ext::FPDFTextObj_GetFont(handle) });
    if font.is_null() {
        return None;
    }
    let length = serial::with_pdfium(|| unsafe {
        sys::FPDFFont_GetBaseFontName(font as *mut sys::fpdf_font_t__, std::ptr::null_mut(), 0)
    });
    if length == 0 {
        return None;
    }
    let mut buffer = vec![0u8; length];
    let copied = serial::with_pdfium(|| unsafe {
        sys::FPDFFont_GetBaseFontName(
            font as *mut sys::fpdf_font_t__,
            buffer.as_mut_ptr() as *mut c_char,
            buffer.len(),
        )
    });
    if copied == 0 {
        return None;
    }
    let name = CStr::from_bytes_with_nul(&buffer).ok()?.to_str().ok()?;
    let base = if name.len() > 7 && name.as_bytes()[6] == b'+' {
        &name[7..]
    } else {
        name
    };
    (!base.is_empty()).then(|| base.to_owned())
}

#[cfg(target_os = "macos")]
fn be_u16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn postscript_name_in_face(data: &[u8], base: usize, num_tables: usize) -> Option<String> {
    for index in 0..num_tables {
        let record = base.checked_add(12 + index * 16)?;
        if data.get(record..record + 4)? != b"name" {
            continue;
        }
        let table = be_u32(data, record + 8)? as usize;
        let length = be_u32(data, record + 12)? as usize;
        let end = table.checked_add(length)?;
        let table_data = data.get(table..end)?;
        let count = be_u16(table_data, 2)? as usize;
        let strings = be_u16(table_data, 4)? as usize;
        for name_index in 0..count {
            let entry = 6 + name_index * 12;
            if be_u16(table_data, entry + 6)? != 6 {
                continue;
            }
            let platform = be_u16(table_data, entry)?;
            let len = be_u16(table_data, entry + 8)? as usize;
            let offset = strings + be_u16(table_data, entry + 10)? as usize;
            let raw = table_data.get(offset..offset + len)?;
            let name = if platform == 1 {
                String::from_utf8_lossy(raw).into_owned()
            } else {
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            };
            return Some(name);
        }
    }
    None
}

/// Port of ArcPDFKit `SystemFontInfo.singleFaceData`: a CJK family is packed
/// into a TTC; HarfBuzz's `hb_face_create(blob, 0)` would always pick the first
/// member. Rebuild the member matching `postscript_name` as a standalone sfnt
/// so the requested weight is actually embedded.
#[cfg(target_os = "macos")]
fn single_face_data(postscript_name: &str, data: &[u8]) -> Vec<u8> {
    if data.len() < 12 || be_u32(data, 0) != Some(0x7474_6366) {
        return data.to_vec();
    }
    let Some(count) = be_u32(data, 8).map(|count| count as usize) else {
        return data.to_vec();
    };
    for index in 0..count {
        let Some(base) = be_u32(data, 12 + index * 4).map(|base| base as usize) else {
            continue;
        };
        let Some(magic) = be_u32(data, base) else { continue };
        if !matches!(magic, 0x0001_0000 | 0x4F54_544F | 0x7472_7565) {
            continue;
        }
        let Some(num_tables) = be_u16(data, base + 4).map(|n| n as usize) else {
            continue;
        };
        if postscript_name_in_face(data, base, num_tables).as_deref() != Some(postscript_name) {
            continue;
        }

        let directory_end = 12 + num_tables * 16;
        let mut next_offset = directory_end;
        let mut records = Vec::with_capacity(num_tables);
        for table in 0..num_tables {
            let record = base + 12 + table * 16;
            let Some(tag) = data.get(record..record + 4) else {
                return data.to_vec();
            };
            let Some(checksum) = data.get(record + 4..record + 8) else {
                return data.to_vec();
            };
            let Some(short_size) = be_u32(data, record + 8) else {
                return data.to_vec();
            };
            let Some(length) = be_u32(data, record + 12) else {
                return data.to_vec();
            };
            let start = short_size as usize;
            let size = length as usize;
            if start.checked_add(size).is_none_or(|end| end > data.len()) {
                return data.to_vec();
            }
            records.push((
                tag.to_vec(),
                checksum.to_vec(),
                length,
                start,
                next_offset as u32,
            ));
            next_offset += size.next_multiple_of(4);
        }

        let mut out = Vec::with_capacity(next_offset);
        out.extend_from_slice(&data[base..base + 12]);
        for (tag, checksum, length, _, offset) in &records {
            out.extend_from_slice(tag);
            out.extend_from_slice(checksum);
            out.extend_from_slice(&offset.to_be_bytes());
            out.extend_from_slice(&length.to_be_bytes());
        }
        for (_, _, length, start, _) in &records {
            let end = start + *length as usize;
            out.extend_from_slice(&data[*start..end]);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        return out;
    }
    data.to_vec()
}

#[cfg(target_os = "macos")]
fn load_system_font_bytes(name: &str) -> Option<Vec<u8>> {
    let font = core_text::font::new_from_name(name, 12.0).ok()?;
    let bytes = std::fs::read(font.url()?.to_path()?).ok()?;
    Some(single_face_data(name, &bytes))
}

#[cfg(not(target_os = "macos"))]
fn load_system_font_bytes(_name: &str) -> Option<Vec<u8>> {
    None
}

/// Port of ArcPDFKit `FontSelector.selectFontForCharacter` + `createAndAddFont`
/// for the write-back path: when the object's existing (usually already
/// subsetted) font cannot encode a newly typed character, build a fresh
/// Type0/Identity-H subset that covers the whole object, register it on the
/// page and rebind the text object to it before writing charcodes.
fn ensure_cjk_charcodes(
    page: &super::Page<'_>,
    handle: ext::FPDF_PAGEOBJECT,
    characters: &[CharacterInfo],
    current: Vec<u32>,
) -> Result<Vec<u32>> {
    let Some(index) = current.iter().position(|code| invalid_charcode(*code)) else {
        return Ok(current);
    };
    let target = semantic_unicode(&characters[index]).ok_or_else(|| {
        EngineError::new("typed character is outside the BMP subset font range")
    })?;

    let mut unicodes = Vec::with_capacity(characters.len() + 1);
    for character in characters {
        if let Some(unicode) = semantic_unicode(character) {
            let unit = unicode as u16;
            if !unicodes.contains(&unit) {
                unicodes.push(unit);
            }
        }
    }
    if !unicodes.contains(&(target as u16)) {
        unicodes.push(target as u16);
    }

    // Same candidate order as ArcPDFKit FontSelector: inherit the adjacent
    // family first, then the CJK system fallback.
    let mut candidates: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(name) = preferred_system_font_name(handle) {
        if let Some(bytes) = load_system_font_bytes(&name) {
            candidates.push((name, bytes));
        }
    }
    if let Some(bytes) = load_system_font_bytes("PingFangSC-Regular") {
        candidates.push(("PingFangSC-Regular".to_owned(), bytes));
    }
    let mut font = std::ptr::null_mut();
    let mut target_code = 0u32;
    for (font_name, font_data) in candidates {
        let Ok(font_name) = std::ffi::CString::new(font_name) else {
            continue;
        };
        let candidate = serial::with_pdfium(|| unsafe {
            ext::FPDFFont_CreateType0FromSubset(
                page.document_handle() as *mut ext::fpdf_document_t__,
                font_data.as_ptr() as *const std::ffi::c_void,
                font_data.len() as std::os::raw::c_ulong,
                unicodes.as_ptr(),
                unicodes.len() as i32,
                font_name.as_ptr(),
            )
        });
        if candidate.is_null() {
            continue;
        }
        let code = serial::with_pdfium(|| unsafe {
            ext::FPDFFont_GetCharCode(candidate, target)
        });
        if invalid_charcode(code) {
            serial::with_pdfium(|| unsafe {
                sys::FPDFFont_Close(candidate as *mut sys::fpdf_font_t__);
            });
            continue;
        }
        font = candidate;
        target_code = code;
        break;
    }
    if font.is_null() || invalid_charcode(target_code) {
        return Err(EngineError::new(format!(
            "no system font can encode U+{:04X} for text edit",
            target
        )));
    }

    let mut resource_length: std::os::raw::c_ulong = 0;
    let queried = serial::with_pdfium(|| unsafe {
        ext::FPDFPage_AddFont(
            page.handle.as_ptr() as *mut ext::fpdf_page_t__,
            font,
            std::ptr::null_mut(),
            &mut resource_length,
        )
    });
    let mut resource_name = vec![0u8; resource_length as usize];
    let added = serial::with_pdfium(|| unsafe {
        ext::FPDFPage_AddFont(
            page.handle.as_ptr() as *mut ext::fpdf_page_t__,
            font,
            resource_name.as_mut_ptr() as *mut std::os::raw::c_char,
            &mut resource_length,
        )
    });
    if queried == 0 || added == 0 || resource_name.is_empty() {
        return Err(EngineError::new("FPDFPage_AddFont failed for CJK subset"));
    }

    let bound = serial::with_pdfium(|| unsafe { ext::FPDFTextObj_SetFont(handle, font) });
    if bound == 0 {
        return Err(EngineError::new(
            "FPDFTextObj_SetFont failed for CJK subset font",
        ));
    }

    // The new font covers the object as one run (macOS rebuilds per-run text
    // objects); every charcode must now come from that font's GID/CID mapping.
    let mut codes = Vec::with_capacity(characters.len());
    for character in characters {
        let unicode = semantic_unicode(character).ok_or_else(|| {
            EngineError::new("character in CJK subset run has no semantic Unicode")
        })?;
        let mapped = serial::with_pdfium(|| unsafe {
            ext::FPDFFont_GetCharCode(font, unicode)
        });
        if invalid_charcode(mapped) {
            return Err(EngineError::new(format!(
                "CJK subset font does not cover U+{:04X}",
                unicode
            )));
        }
        codes.push(mapped);
    }
    Ok(codes)
}

/// Write a `TextModel` back to the page objects it came from. Each object's
/// glyph run is encoded through `FPDFTextObj_SetCharcodesWithKerning2`, which
/// takes explicit raw charcodes and lengths (the safe variant that preserves
/// ligatures and bounds all buffers).
pub fn apply_text_model(page: &super::Page<'_>, model: &TextModel) -> Result<()> {
    if !model.is_order_isomorphic() {
        return Err(EngineError::new("text model violates order isomorphism"));
    }
    let objects = page.objects();
    let text_objects: Vec<_> = objects
        .iter()
        .filter(|object| object.object_type() == sys::FPDF_PAGEOBJ_TEXT as i32)
        .collect();
    if text_objects.len() < model.objects.len() {
        return Err(EngineError::new(
            "text model references more objects than the page has",
        ));
    }
    for (slot, info) in model.objects.iter().enumerate() {
        let handle = text_objects[slot].handle.as_ptr();
        let characters = &model.characters[info.char_start..info.char_end];
        // Inserted glyphs carry `char_code == 0` and a semantic char. Resolve
        // them through the object's own font first; if that font is an already
        // subsetted font without the new glyph, build a CJK subset and rebind
        // the object, matching ArcPDFKit `FontSelector` + reflow semantics.
        let charcodes = ensure_cjk_charcodes(
            page,
            handle as ext::FPDF_PAGEOBJECT,
            characters,
            resolve_charcodes(handle as ext::FPDF_PAGEOBJECT, characters),
        )?;
        // `SetSegments` replaces the object's char array wholesale, so the
        // object's character count may grow/shrink. An empty slice clears the
        // text via one zero-length segment (ext requires segment_count >= 1).
        let lengths: Vec<i32> = if characters.is_empty() {
            vec![0]
        } else {
            characters
                .iter()
                .map(|c| if c.is_hard_line_break { 0 } else { 1 })
                .collect()
        };
        let kernings: Vec<f32> = characters
            .iter()
            .take(characters.len().saturating_sub(1))
            .map(|c| c.kerning_after)
            .collect();
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_SetCharcodesWithKerning2(
                handle as ext::FPDF_PAGEOBJECT,
                charcodes.as_ptr(),
                charcodes.len() as i32,
                lengths.as_ptr(),
                kernings.as_ptr(),
                lengths.len() as i32,
            )
        });
        if ok == 0 {
            return Err(EngineError::new(format!(
                "FPDFTextObj_SetCharcodesWithKerning2 failed for object {slot}"
            )));
        }
        let char_spacing = characters
            .first()
            .map(|c| c.char_spacing)
            .unwrap_or(info.char_spacing);
        let word_spacing = characters
            .first()
            .map(|c| c.word_spacing)
            .unwrap_or(info.word_spacing);
        serial::with_pdfium(|| unsafe {
            ext::FPDFTextObj_SetCharSpacing(handle as ext::FPDF_PAGEOBJECT, char_spacing);
            ext::FPDFTextObj_SetWordSpacing(handle as ext::FPDF_PAGEOBJECT, word_spacing);
        });
    }
    Ok(())
}

/// Apply a `TextModel` back to the page objects it came from and immediately
/// regenerate the page's content stream on the same page handle.
///
/// PDFium rebuilds page objects from the content stream on every
/// `FPDF_LoadPage`. Doing write-back and `FPDFPage_GenerateContent` on
/// separate handles loses the in-memory edit, so this combined entry point is
/// the only safe way to persist a text change.
pub fn apply_text_model_and_generate_content(
    page: &super::Page<'_>,
    model: &TextModel,
) -> Result<()> {
    apply_text_model(page, model)?;
    let ok = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GenerateContent(page.handle.as_ptr())
    });
    if ok == 0 {
        return Err(EngineError::new(format!(
            "FPDFPage_GenerateContent failed after text edit on page {}",
            page.id().0
        )));
    }
    Ok(())
}

/// Resolve each character's raw charcode for write-back. Inserted glyphs use
/// `char_code == 0` plus a semantic char and are mapped through the object's
/// font (`FPDFFont_GetCharCode`); unmapped or pre-existing glyphs keep their
/// stored charcode.
fn resolve_charcodes(handle: ext::FPDF_PAGEOBJECT, characters: &[CharacterInfo]) -> Vec<u32> {
    let font = serial::with_pdfium(|| unsafe { ext::FPDFTextObj_GetFont(handle) });
    characters
        .iter()
        .map(|character| {
            if character.char_code == 0 {
                if let Some(ch) = character.semantic_text.chars().next() {
                    if !font.is_null() {
                        let mapped = serial::with_pdfium(|| unsafe {
                            ext::FPDFFont_GetCharCode(font, ch as u32)
                        });
                        if !invalid_charcode(mapped) {
                            return mapped;
                        }
                    }
                }
            }
            character.char_code
        })
        .collect()
}

fn semantic_string_of(handle: ext::FPDF_PAGEOBJECT, index: usize) -> String {
    unsafe {
        let len = ext::FPDFTextObj_GetCharUnicodeString(handle, index as i32, std::ptr::null_mut(), 0);
        if len == 0 {
            return String::new();
        }
        let mut units = vec![0u16; len as usize];
        let written = ext::FPDFTextObj_GetCharUnicodeString(
            handle,
            index as i32,
            units.as_mut_ptr(),
            len,
        );
        units.truncate(written as usize);
        String::from_utf16_lossy(&units)
    }
}

fn rect_of(handle: ext::FPDF_PAGEOBJECT, index: usize) -> Rect {
    let mut left = 0.0f64;
    let mut right = 0.0f64;
    let mut bottom = 0.0f64;
    let mut top = 0.0f64;
    let ok = serial::with_pdfium(|| unsafe {
        ext::FPDFTextObj_GetCharBox(
            handle,
            index as i32,
            &mut left,
            &mut right,
            &mut bottom,
            &mut top,
        )
    });
    if ok == 0 {
        Rect::new(0.0, 0.0, 0.0, 0.0)
    } else {
        Rect::new(
            left as f32,
            bottom as f32,
            (right - left) as f32,
            (top - bottom) as f32,
        )
    }
}

fn font_name_of(handle: ext::FPDF_PAGEOBJECT) -> String {
    let font = serial::with_pdfium(|| unsafe { ext::FPDFTextObj_GetFont(handle) });
    if font.is_null() {
        return String::new();
    }
    let mut bytes = vec![0i8; 256];
    let written = serial::with_pdfium(|| unsafe {
        ext::FPDFFont_GetFamilyName(font, bytes.as_mut_ptr() as *mut std::os::raw::c_char, bytes.len())
    });
    if written == 0 {
        return String::new();
    }
    let valid = bytes[..written.min(bytes.len())]
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect::<Vec<u8>>();
    String::from_utf8_lossy(&valid).into_owned()
}

/// Snapshot for undo/redo of a text edit: full before/after models plus the
/// page identity. No PDFium handle is stored.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEditSnapshot {
    pub page: PageId,
    pub before: TextModel,
    pub after: TextModel,
}

/// A reversible text-model command. `target` is the model to install;
/// `inverse` is installed on the next replay so undo/redo stay symmetric.
#[derive(Debug)]
pub struct TextModelCommand {
    page: PageId,
    target: TextModel,
    inverse: TextModel,
}

impl TextModelCommand {
    pub fn new(page: PageId, target: TextModel, inverse: TextModel) -> Self {
        Self {
            page,
            target,
            inverse,
        }
    }
}

impl super::Command for TextModelCommand {
    fn label(&self) -> &'static str {
        "Edit text"
    }

    fn touches_content(&self) -> bool {
        true
    }

    fn execute(&self) -> Result<Box<dyn super::Command>> {
        let document = super::commands::current_document()?;
        let page = document.page(self.page)?;
        apply_text_model_and_generate_content(&page, &self.target)?;
        Ok(Box::new(TextModelCommand {
            page: self.page,
            target: self.inverse.clone(),
            inverse: self.target.clone(),
        }))
    }
}

impl TextEditSnapshot {
    /// Undo/redo commands for this committed snapshot. Undo installs
    /// `before`, redo installs `after`; each returns its symmetric inverse.
    pub fn commands(&self) -> (Box<dyn super::Command>, Box<dyn super::Command>) {
        (
            Box::new(TextModelCommand::new(
                self.page,
                self.before.clone(),
                self.after.clone(),
            )),
            Box::new(TextModelCommand::new(
                self.page,
                self.after.clone(),
                self.before.clone(),
            )),
        )
    }
}
