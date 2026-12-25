use crate::markup;
use arc_pdf_model::{AnnotationEdit, AnnotationKind, AnnotationState, Rect};
use arc_pdfium::{to_pdfium, with_pdfium, Annotation, EngineError, Page, Result};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::os::raw::c_char;
use std::ptr::NonNull;

const SHAPE_TYPE_KEY: &[u8] = b"QLShapeType\0";
const SHAPE_TYPE_KEY_NAME: &str = "QLShapeType";

type InkStrokes = Vec<Vec<sys::FS_POINTF>>;

pub fn create_annotation(page: &Page<'_>, edit: &AnnotationEdit) -> Result<usize> {
    let height = page.size()?.height;
    let raw = match edit.kind {
        AnnotationKind::TextNote => AnnotationKindRaw::Text,
        AnnotationKind::Ink | AnnotationKind::Highlighter => AnnotationKindRaw::Ink,
        AnnotationKind::Rectangle => AnnotationKindRaw::Square,
        AnnotationKind::Circle => AnnotationKindRaw::Circle,
        AnnotationKind::Line | AnnotationKind::Arrow => AnnotationKindRaw::Line,
        AnnotationKind::Stamp => AnnotationKindRaw::Stamp,
        AnnotationKind::Link => AnnotationKindRaw::Link,
    };

    let left = edit.rect.origin.x;
    let bottom = height - (edit.rect.origin.y + edit.rect.size.height);
    let right = left + edit.rect.size.width;
    let top = height - edit.rect.origin.y;
    let pdf_rect = sys::FS_RECTF {
        left,
        bottom,
        right,
        top,
    };

    let annot = with_pdfium(|| unsafe { sys::FPDFPage_CreateAnnot(page.handle(), raw.value()) });
    if annot.is_null() {
        return Err(EngineError::new("FPDFPage_CreateAnnot failed"));
    }
    if with_pdfium(|| unsafe { sys::FPDFAnnot_SetRect(annot, &pdf_rect) }) == 0 {
        return Err(EngineError::new("FPDFAnnot_SetRect failed"));
    }

    let (r, g, b) = edit.color;
    let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let alpha = (edit.opacity.clamp(0.05, 1.0) * 255.0).round() as u32;
    if with_pdfium(|| unsafe {
        sys::FPDFAnnot_SetColor(annot, 0, to_byte(r), to_byte(g), to_byte(b), alpha)
    }) == 0
    {
        return Err(EngineError::new("FPDFAnnot_SetColor failed"));
    }
    with_pdfium(|| unsafe { sys::FPDFAnnot_SetBorder(annot, 0.0, 0.0, edit.line_width) });

    if !edit.points.is_empty() {
        let pdf_points: Vec<sys::FS_POINTF> = edit
            .points
            .iter()
            .map(|p| sys::FS_POINTF {
                x: p.x,
                y: height - p.y,
            })
            .collect();
        if matches!(edit.kind, AnnotationKind::Ink | AnnotationKind::Highlighter) {
            with_pdfium(|| unsafe {
                sys::FPDFAnnot_AddInkStroke(annot, pdf_points.as_ptr(), pdf_points.len())
            });
        }
    }

    if !edit.contents.is_empty() {
        let value = to_pdfium(&edit.contents);
        with_pdfium(|| unsafe {
            sys::FPDFAnnot_SetStringValue(annot, c"Contents".as_ptr(), value.as_ptr())
        });
    }
    if matches!(
        edit.kind,
        AnnotationKind::Rectangle
            | AnnotationKind::Circle
            | AnnotationKind::Line
            | AnnotationKind::Arrow
    ) {
        let type_value = to_pdfium(edit.kind.label());
        with_pdfium(|| unsafe {
            sys::FPDFAnnot_SetStringValue(
                annot,
                SHAPE_TYPE_KEY.as_ptr() as *const std::os::raw::c_char,
                type_value.as_ptr(),
            )
        });
    }

    let ap = appearance_stream(edit, &pdf_rect, height);
    let ap_wide = to_pdfium(&ap);
    let blend = b"Normal\0";
    if with_pdfium(|| unsafe {
        ext::FPDFAnnot_SetAppearance(
            annot as ext::FPDF_ANNOTATION,
            0,
            ap_wide.as_ptr(),
            blend.as_ptr() as *const c_char,
        )
    }) == 0
    {
        return Err(EngineError::new("FPDFAnnot_SetAppearance failed"));
    }

    let index = with_pdfium(|| unsafe { sys::FPDFPage_GetAnnotIndex(page.handle(), annot) });
    if index < 0 {
        return Err(EngineError::new("FPDFPage_GetAnnotIndex failed"));
    }
    Ok(index as usize)
}

pub fn remove_annotation(page: &Page<'_>, index: usize) -> Result<()> {
    let ok = with_pdfium(|| unsafe {
        sys::FPDFPage_RemoveAnnot(page.handle(), index as std::os::raw::c_int)
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFPage_RemoveAnnot failed"));
    }
    Ok(())
}

pub fn annotation_state_at(page: &Page<'_>, index: usize) -> Option<AnnotationState> {
    let raw = with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnot(page.handle(), index as std::os::raw::c_int)
    });
    let handle = NonNull::new(raw)?;
    let annot = Annotation::load(handle);
    let subtype_raw = with_pdfium(|| unsafe { sys::FPDFAnnot_GetSubtype(raw) }) as i32;
    let height = page.size().ok()?.height;
    if height <= 0.0 {
        return None;
    }

    let mut pdf_rect = sys::FS_RECTF {
        left: 0.,
        bottom: 0.,
        right: 0.,
        top: 0.,
    };
    if with_pdfium(|| unsafe { sys::FPDFAnnot_GetRect(raw, &mut pdf_rect) }) == 0 {
        return None;
    }

    let (color, alpha) =
        read_color_from_dict(raw, ext::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_Color)
            .unwrap_or(((0.0, 0.0, 0.0), 1.0));
    let (fill_color, fill_alpha) = match read_color_from_dict(
        raw,
        ext::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_InteriorColor,
    ) {
        Some((rgb, a)) => (Some(rgb), a),
        None => (None, 1.0),
    };

    let quads = (0..annot.quad_count())
        .filter_map(|quad_index| annot.quad(quad_index))
        .collect();

    Some(AnnotationState {
        page: page.id(),
        index,
        subtype_raw,
        rect: Rect::new(
            pdf_rect.left,
            height - pdf_rect.top,
            (pdf_rect.right - pdf_rect.left).max(0.0),
            (pdf_rect.top - pdf_rect.bottom).max(0.0),
        ),
        color,
        alpha,
        fill_color,
        fill_alpha,
        border_width: read_border_width(raw),
        contents: annot.string_value("Contents").unwrap_or_default(),
        // PDF annotation author is the standard /T entry. ArcPDFKit reads /T;
        // the previous "Title" key was non-standard and left the list blank.
        title: annot
            .string_value("T")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| annot.string_value("Title").ok())
            .unwrap_or_default(),
        name: annot.string_value("Name").unwrap_or_default(),
        date_format: annot.string_value("DateFormat").unwrap_or_default(),
        quads,
        shape_type: annot.string_value(SHAPE_TYPE_KEY_NAME).unwrap_or_default(),
    })
}

pub fn update_annotation(page: &Page<'_>, index: usize, state: &AnnotationState) -> Result<()> {
    let raw = with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnot(page.handle(), index as std::os::raw::c_int)
    });
    if raw.is_null() {
        return Err(EngineError::new("annotation not found"));
    }
    let before_raw = with_pdfium(|| unsafe { sys::FPDFAnnot_GetSubtype(raw) }) as i32;
    if is_markup_subtype(before_raw) && is_markup_subtype(state.subtype_raw) {
        if before_raw != state.subtype_raw {
            let ok = with_pdfium(|| unsafe {
                ext::FPDFAnnot_SetSubtype(
                    raw as ext::FPDF_ANNOTATION,
                    state.subtype_raw as ext::FPDF_ANNOTATION_SUBTYPE,
                )
            });
            if ok == 0 {
                return Err(EngineError::new("FPDFAnnot_SetSubtype failed"));
            }
        }
    } else if before_raw != state.subtype_raw {
        return Err(EngineError::new("annotation subtype cannot be changed"));
    }

    // FPDFAnnot_SetBorder removes /AP, so remember whether an appearance needs
    // to be rebuilt before touching the dictionary.
    let needs_ap = has_appearance(raw);
    let annot = Annotation::load(NonNull::new(raw).expect("checked non-null annotation"));
    let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;

    if let Some((r, g, b)) = state.fill_color {
        let ok = with_pdfium(|| unsafe {
            ext::FPDFAnnot_SetColorToDict(
                raw as ext::FPDF_ANNOTATION,
                ext::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_InteriorColor,
                to_byte(r),
                to_byte(g),
                to_byte(b),
                to_byte(state.fill_alpha),
            )
        });
        if ok == 0 {
            return Err(EngineError::new("FPDFAnnot_SetColorToDict failed for /IC"));
        }
    }
    let (r, g, b) = state.color;
    let ok = with_pdfium(|| unsafe {
        ext::FPDFAnnot_SetColorToDict(
            raw as ext::FPDF_ANNOTATION,
            ext::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_Color,
            to_byte(r),
            to_byte(g),
            to_byte(b),
            to_byte(state.alpha),
        )
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFAnnot_SetColorToDict failed for /C"));
    }

    annot.set_string_value("Contents", &state.contents)?;
    annot.set_string_value("T", &state.title)?;
    annot.set_string_value("Name", &state.name)?;
    annot.set_string_value("DateFormat", &state.date_format)?;
    annot.set_string_value(SHAPE_TYPE_KEY_NAME, &state.shape_type)?;

    if with_pdfium(|| unsafe {
        sys::FPDFAnnot_SetBorder(raw, 0.0, 0.0, state.border_width.max(0.0))
    }) == 0
    {
        return Err(EngineError::new("FPDFAnnot_SetBorder failed"));
    }
    write_quads(raw, &state.quads)?;

    if needs_ap {
        regenerate_appearance(page, raw, state)?;
    }
    Ok(())
}

pub fn annotation_edit_at(page: &Page<'_>, index: usize) -> Option<AnnotationEdit> {
    let annot = with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnot(page.handle(), index as std::os::raw::c_int)
    });
    if annot.is_null() {
        return None;
    }
    let subtype =
        AnnotationSubtypeLocal::from_raw(
            with_pdfium(|| unsafe { sys::FPDFAnnot_GetSubtype(annot) }) as i32,
        );
    let height = page.size().ok()?.height;
    let mut pdf_rect = sys::FS_RECTF {
        left: 0.,
        bottom: 0.,
        right: 0.,
        top: 0.,
    };
    if with_pdfium(|| unsafe { sys::FPDFAnnot_GetRect(annot, &mut pdf_rect) }) == 0 {
        return None;
    }
    let ((cr, cg, cb), ca) = read_color_from_dict(
        annot,
        ext::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_Color,
    )
    .unwrap_or(((0.0, 0.0, 0.0), 1.0));
    let mut r = (cr * 255.0).round() as u32;
    let mut g = (cg * 255.0).round() as u32;
    let mut b = (cb * 255.0).round() as u32;
    let mut a = (ca * 255.0).round() as u32;
    if r == 0 && g == 0 && b == 0 {
        with_pdfium(|| unsafe { sys::FPDFAnnot_GetColor(annot, 0, &mut r, &mut g, &mut b, &mut a) });
    }
    let mut hr = 0f32;
    let mut vr = 0f32;
    let mut line_width = 1f32;
    with_pdfium(|| unsafe { sys::FPDFAnnot_GetBorder(annot, &mut hr, &mut vr, &mut line_width) });
    let contents = read_string(annot, b"Contents\0");
    let shape_type = read_string(annot, SHAPE_TYPE_KEY);

    let mut points = Vec::new();
    if subtype == AnnotationSubtypeLocal::Ink {
        let count = with_pdfium(|| unsafe { sys::FPDFAnnot_GetInkListCount(annot) });
        for path in 0..count {
            let len = with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetInkListPath(annot, path, std::ptr::null_mut(), 0)
            });
            if len == 0 {
                continue;
            }
            let mut buffer = vec![sys::FS_POINTF { x: 0., y: 0. }; len as usize];
            let read = with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetInkListPath(annot, path, buffer.as_mut_ptr(), len)
            });
            points.extend(
                buffer
                    .into_iter()
                    .take(read as usize)
                    .map(|p| arc_pdf_model::Vec2::new(p.x, height - p.y)),
            );
        }
    } else if subtype == AnnotationSubtypeLocal::Line {
        let mut start = sys::FS_POINTF { x: 0., y: 0. };
        let mut end = sys::FS_POINTF { x: 0., y: 0. };
        if with_pdfium(|| unsafe { sys::FPDFAnnot_GetLine(annot, &mut start, &mut end) }) != 0 {
            points = vec![
                arc_pdf_model::Vec2::new(start.x, height - start.y),
                arc_pdf_model::Vec2::new(end.x, height - end.y),
            ];
        }
    }

    let kind = match subtype {
        AnnotationSubtypeLocal::Text => AnnotationKind::TextNote,
        AnnotationSubtypeLocal::Ink => AnnotationKind::Ink,
        AnnotationSubtypeLocal::Line if shape_type == AnnotationKind::Arrow.label() => {
            AnnotationKind::Arrow
        }
        AnnotationSubtypeLocal::Line => AnnotationKind::Line,
        AnnotationSubtypeLocal::Square => AnnotationKind::Rectangle,
        AnnotationSubtypeLocal::Circle => AnnotationKind::Circle,
        AnnotationSubtypeLocal::Stamp => AnnotationKind::Stamp,
        AnnotationSubtypeLocal::Link => AnnotationKind::Link,
        _ => return None,
    };

    Some(AnnotationEdit {
        page: page.id(),
        kind,
        rect: arc_pdf_model::Rect::new(
            pdf_rect.left,
            height - pdf_rect.top,
            pdf_rect.right - pdf_rect.left,
            pdf_rect.top - pdf_rect.bottom,
        ),
        points,
        color: (r as f32 / 255., g as f32 / 255., b as f32 / 255.),
        opacity: a as f32 / 255.,
        line_width,
        contents,
    })
}

pub fn move_ink_annotation(
    page: &Page<'_>,
    index: usize,
    dx: f32,
    dy: f32,
) -> Result<(InkStrokes, InkStrokes)> {
    let annot = with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnot(page.handle(), index as std::os::raw::c_int)
    });
    if annot.is_null() {
        return Err(EngineError::new("annotation not found"));
    }
    let subtype = with_pdfium(|| unsafe { sys::FPDFAnnot_GetSubtype(annot) }) as i32;
    // 15 == PDFANNOT_INK in this PDFium build (see AnnotationSubtypeLocal).
    if subtype != 15 {
        return Err(EngineError::new("annotation is not ink"));
    }

    // Read all strokes in PDF coordinates.
    let old_strokes: Vec<Vec<sys::FS_POINTF>> = with_pdfium(|| unsafe {
        let count = sys::FPDFAnnot_GetInkListCount(annot);
        let mut strokes = Vec::new();
        for path in 0..count {
            let len = sys::FPDFAnnot_GetInkListPath(annot, path, std::ptr::null_mut(), 0);
            if len == 0 {
                continue;
            }
            let mut buffer = vec![sys::FS_POINTF { x: 0., y: 0. }; len as usize];
            let written = sys::FPDFAnnot_GetInkListPath(annot, path, buffer.as_mut_ptr(), len);
            strokes.push(buffer[..(written as usize).min(buffer.len())].to_vec());
        }
        strokes
    });
    log::info!(
        "[InkDrag] engine move_ink: index={} dx={:.2} dy={:.2} strokes={} pts0={}",
        index,
        dx,
        dy,
        old_strokes.len(),
        old_strokes.first().map(|s| s.len()).unwrap_or(0),
    );
    if old_strokes.is_empty() {
        return Err(EngineError::new("ink annotation has no strokes"));
    }

    // Read current rect and style before rewriting the InkList, which clears /C.
    let mut edit = annotation_edit_at(page, index)
        .ok_or_else(|| EngineError::new("annotation geometry snapshot failed"))?;
    let mut rect = sys::FS_RECTF {
        left: 0.,
        bottom: 0.,
        right: 0.,
        top: 0.,
    };
    if with_pdfium(|| unsafe { sys::FPDFAnnot_GetRect(annot, &mut rect) }) == 0 {
        return Err(EngineError::new("FPDFAnnot_GetRect failed"));
    }

    // Remove the old InkList and write back translated strokes.
    with_pdfium(|| unsafe { sys::FPDFAnnot_RemoveInkList(annot) });
    let new_strokes: Vec<Vec<sys::FS_POINTF>> = old_strokes
        .iter()
        .map(|stroke| {
            stroke
                .iter()
                .map(|p| sys::FS_POINTF {
                    x: p.x + dx,
                    y: p.y + dy,
                })
                .collect()
        })
        .collect();
    for stroke in &new_strokes {
        with_pdfium(|| unsafe {
            sys::FPDFAnnot_AddInkStroke(annot, stroke.as_ptr(), stroke.len())
        });
    }

    // Translate the annotation rect to match.
    let new_rect = sys::FS_RECTF {
        left: rect.left + dx,
        bottom: rect.bottom + dy,
        right: rect.right + dx,
        top: rect.top + dy,
    };
    if with_pdfium(|| unsafe { sys::FPDFAnnot_SetRect(annot, &new_rect) }) == 0 {
        return Err(EngineError::new("FPDFAnnot_SetRect failed"));
    }

    // Restore /C and /BS (cleared by RemoveInkList) before rebuilding /AP.
    let (r, g, b) = edit.color;
    let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let alpha = (edit.opacity.clamp(0.05, 1.0) * 255.0).round() as u32;
    with_pdfium(|| unsafe {
        sys::FPDFAnnot_SetColor(annot, 0, to_byte(r), to_byte(g), to_byte(b), alpha)
    });
    with_pdfium(|| unsafe {
        sys::FPDFAnnot_SetBorder(annot, 0.0, 0.0, edit.line_width)
    });

    let height = page.size()?.height;
    edit.points = edit
        .points
        .iter()
        .map(|point| arc_pdf_model::Vec2::new(point.x + dx, point.y - dy))
        .collect();
    edit.rect = arc_pdf_model::Rect::new(
        new_rect.left,
        height - new_rect.top,
        new_rect.right - new_rect.left,
        new_rect.top - new_rect.bottom,
    );
    let pdf_rect = view_rect_to_pdf(edit.rect, height);
    let stream = appearance_stream(&edit, &pdf_rect, height);
    set_appearance(annot, &stream, b"Normal\0")?;
    log::info!(
        "[InkDrag] engine move_ink OK: appearance rebuilt, rect=({:.1},{:.1},{:.1},{:.1})",
        new_rect.left,
        new_rect.bottom,
        new_rect.right,
        new_rect.top
    );

    Ok((old_strokes, new_strokes))
}

fn is_markup_subtype(raw: i32) -> bool {
    (9..=12).contains(&raw)
}

fn read_color_from_dict(
    annot: sys::FPDF_ANNOTATION,
    color_type: ext::FPDFANNOT_COLORTYPE,
) -> Option<((f32, f32, f32), f32)> {
    let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
    let ok = with_pdfium(|| unsafe {
        ext::FPDFAnnot_GetColorFromDict(
            annot as ext::FPDF_ANNOTATION,
            color_type,
            &mut r,
            &mut g,
            &mut b,
            &mut a,
        )
    });
    (ok != 0).then(|| {
        (
            (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0),
            a as f32 / 255.0,
        )
    })
}

fn read_border_width(annot: sys::FPDF_ANNOTATION) -> f32 {
    let mut style = ext::FPDFExt_BorderStyle_FPDFExt_BorderStyle_Solid;
    let mut width = 1.0f32;
    let mut dash_count = 0i32;
    let mut line_cap = 1i32;
    let mut line_join = 1i32;
    let ok = with_pdfium(|| unsafe {
        ext::FPDFAnnot_GetBorderStyle(
            annot as ext::FPDF_ANNOTATION,
            &mut style,
            &mut width,
            std::ptr::null_mut(),
            &mut dash_count,
            &mut line_cap,
            &mut line_join,
        )
    });
    if ok != 0 {
        return width.max(0.0);
    }
    let (mut horizontal, mut vertical, mut fallback) = (0.0f32, 0.0f32, 1.0f32);
    if with_pdfium(|| unsafe {
        sys::FPDFAnnot_GetBorder(annot, &mut horizontal, &mut vertical, &mut fallback)
    }) == 0
    {
        1.0
    } else {
        fallback.max(0.0)
    }
}

fn has_appearance(annot: sys::FPDF_ANNOTATION) -> bool {
    let mut bbox = ext::FS_RECTF {
        left: 0.0,
        bottom: 0.0,
        right: 0.0,
        top: 0.0,
    };
    with_pdfium(|| unsafe {
        ext::FPDFAnnot_GetAppearanceBBox(annot as ext::FPDF_ANNOTATION, 0, &mut bbox)
    }) != 0
}

fn quad_from_array(values: [f32; 8]) -> ext::FS_QUADPOINTSF {
    ext::FS_QUADPOINTSF {
        x1: values[0],
        y1: values[1],
        x2: values[2],
        y2: values[3],
        x3: values[4],
        y3: values[5],
        x4: values[6],
        y4: values[7],
    }
}

fn write_quads(annot: sys::FPDF_ANNOTATION, quads: &[[f32; 8]]) -> Result<()> {
    if quads.is_empty() {
        return Ok(());
    }
    let ext_annot = annot as ext::FPDF_ANNOTATION;
    let existing = with_pdfium(|| unsafe { sys::FPDFAnnot_CountAttachmentPoints(annot) });
    let zero = quad_from_array([0.0; 8]);
    for _ in existing..quads.len() {
        if with_pdfium(|| unsafe { ext::FPDFAnnot_AppendAttachmentPoints(ext_annot, &zero) }) == 0 {
            return Err(EngineError::new("FPDFAnnot_AppendAttachmentPoints failed"));
        }
    }
    for (index, values) in quads.iter().enumerate() {
        let quad = quad_from_array(*values);
        if with_pdfium(|| unsafe { ext::FPDFAnnot_SetAttachmentPoints(ext_annot, index, &quad) })
            == 0
        {
            return Err(EngineError::new("FPDFAnnot_SetAttachmentPoints failed"));
        }
    }
    // PDFium has no public "clear quad" API. Collapse surplus quads to a
    // zero-area point so they cannot affect the rebuilt appearance while the
    // annotation index remains stable.
    for index in quads.len()..existing.max(quads.len()) {
        if with_pdfium(|| unsafe { ext::FPDFAnnot_SetAttachmentPoints(ext_annot, index, &zero) })
            == 0
        {
            return Err(EngineError::new("FPDFAnnot_SetAttachmentPoints failed"));
        }
    }
    Ok(())
}

fn view_rect_to_pdf(rect: Rect, height: f32) -> sys::FS_RECTF {
    sys::FS_RECTF {
        left: rect.origin.x,
        bottom: height - (rect.origin.y + rect.size.height),
        right: rect.origin.x + rect.size.width,
        top: height - rect.origin.y,
    }
}

fn regenerate_appearance(
    page: &Page<'_>,
    annot: sys::FPDF_ANNOTATION,
    state: &AnnotationState,
) -> Result<()> {
    if is_markup_subtype(state.subtype_raw) {
        return markup::regenerate_appearance(annot, state.subtype_raw, state.color, &state.quads);
    }

    match state.subtype_raw {
        3 | 13 => {
            // FreeText/Stamp already know how to regenerate from their
            // dictionary keys through the extension bridge.
            if with_pdfium(|| unsafe { ext::FPDFAnnot_GenerateAP(annot as ext::FPDF_ANNOTATION) })
                == 0
            {
                return Err(EngineError::new("FPDFAnnot_GenerateAP failed"));
            }
            Ok(())
        }
        1 | 4 | 5 | 6 | 15 => {
            let mut edit = annotation_edit_at(page, state.index)
                .ok_or_else(|| EngineError::new("annotation geometry snapshot failed"))?;
            edit.color = state.color;
            edit.opacity = state.alpha;
            edit.line_width = state.border_width;
            edit.contents = state.contents.clone();
            let height = page.size()?.height;
            let pdf_rect = view_rect_to_pdf(edit.rect, height);
            let stream = appearance_stream(&edit, &pdf_rect, height);
            set_appearance(annot, &stream, b"Normal\0")
        }
        _ => Ok(()),
    }
}

fn set_appearance(annot: sys::FPDF_ANNOTATION, stream: &str, blend: &[u8]) -> Result<()> {
    let value = to_pdfium(stream);
    let ok = with_pdfium(|| unsafe {
        ext::FPDFAnnot_SetAppearance(
            annot as ext::FPDF_ANNOTATION,
            0,
            value.as_ptr(),
            blend.as_ptr() as *const c_char,
        )
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFAnnot_SetAppearance failed"));
    }
    Ok(())
}

fn read_string(annot: sys::FPDF_ANNOTATION, key: &[u8]) -> String {
    let len = with_pdfium(|| unsafe {
        sys::FPDFAnnot_GetStringValue(
            annot,
            key.as_ptr() as *const std::os::raw::c_char,
            std::ptr::null_mut(),
            0,
        )
    });
    if len <= 1 {
        return String::new();
    }
    let mut buffer = vec![0u16; len as usize];
    with_pdfium(|| unsafe {
        sys::FPDFAnnot_GetStringValue(
            annot,
            key.as_ptr() as *const std::os::raw::c_char,
            buffer.as_mut_ptr(),
            len,
        )
    });
    buffer.pop();
    String::from_utf16_lossy(&buffer)
}

enum AnnotationKindRaw {
    Text,
    Ink,
    Square,
    Circle,
    Line,
    Stamp,
    Link,
}

impl AnnotationKindRaw {
    fn value(self) -> i32 {
        match self {
            Self::Text => 1,
            Self::Ink => 15,
            Self::Square => 5,
            Self::Circle => 6,
            Self::Line => 4,
            Self::Stamp => 13,
            Self::Link => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnnotationSubtypeLocal {
    Unknown,
    Text,
    Line,
    Square,
    Circle,
    Ink,
    Stamp,
    Link,
}

impl AnnotationSubtypeLocal {
    fn from_raw(raw: i32) -> Self {
        match raw {
            2 => Self::Link,
            1 => Self::Text,
            4 => Self::Line,
            5 => Self::Square,
            6 => Self::Circle,
            15 => Self::Ink,
            13 => Self::Stamp,
            _ => Self::Unknown,
        }
    }
}

fn build_note_icon(rect: &sys::FS_RECTF, color: (f32, f32, f32)) -> String {
    let x = |value: f32| rect.left + value;
    let y = |value: f32| rect.bottom + 20.0 - value;
    let (r, g, b) = color;

    let mut out = format!("q 1 J 1 j 1 w {r:.3} {g:.3} {b:.3} rg 0 0 0 RG\n");
    out.push_str(&format!(
        "{:.2} {:.2} m {:.2} {:.2} l\n",
        x(12.5152),
        y(16.0),
        x(16.0),
        y(16.0)
    ));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(17.1046),
        y(16.0),
        x(18.0),
        y(15.1046),
        x(18.0),
        y(14.0)
    ));
    out.push_str(&format!("{:.2} {:.2} l\n", x(18.0), y(5.0)));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(18.0),
        y(3.89543),
        x(17.1046),
        y(3.0),
        x(16.0),
        y(3.0)
    ));
    out.push_str(&format!("{:.2} {:.2} l\n", x(4.0), y(3.0)));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(2.89543),
        y(3.0),
        x(2.0),
        y(3.89543),
        x(2.0),
        y(5.0)
    ));
    out.push_str(&format!("{:.2} {:.2} l\n", x(2.0), y(14.0)));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(2.0),
        y(15.1046),
        x(2.89543),
        y(16.0),
        x(4.0),
        y(16.0)
    ));
    out.push_str(&format!("{:.2} {:.2} l\n", x(7.48477), y(16.0)));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(7.74011),
        y(16.0),
        x(7.98577),
        y(16.0977),
        x(8.1714),
        y(16.273)
    ));
    out.push_str(&format!("{:.2} {:.2} l\n", x(9.31338), y(17.3515)));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(9.69877),
        y(17.7155),
        x(10.3012),
        y(17.7155),
        x(10.6866),
        y(17.3515)
    ));
    out.push_str(&format!("{:.2} {:.2} l\n", x(11.8286), y(16.273)));
    out.push_str(&format!(
        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n",
        x(12.0142),
        y(16.0977),
        x(12.2599),
        y(16.0),
        x(12.5152),
        y(16.0)
    ));
    out.push_str("h B\n");
    out.push_str(&format!(
        "{:.2} {:.2} m {:.2} {:.2} l S\n",
        x(6.0),
        y(7.5),
        x(13.0),
        y(7.5)
    ));
    out.push_str(&format!(
        "{:.2} {:.2} m {:.2} {:.2} l S\n",
        x(6.0),
        y(11.5),
        x(15.0),
        y(11.5)
    ));
    out.push_str("Q\n");
    out
}

fn appearance_stream(edit: &AnnotationEdit, rect: &sys::FS_RECTF, height: f32) -> String {
    let (r, g, b) = edit.color;
    let width = edit.line_width.max(0.5);
    let cx = (rect.left + rect.right) / 2.;
    let cy = (rect.bottom + rect.top) / 2.;
    match edit.kind {
        AnnotationKind::Ink | AnnotationKind::Highlighter => {
            let mut out = format!("q {r:.3} {g:.3} {b:.3} RG {width:.2} w 0 J 1 j\n");
            if let Some(first) = edit.points.first() {
                out.push_str(&format!("{:.2} {:.2} m\n", first.x, height - first.y));
                for point in edit.points.iter().skip(1) {
                    out.push_str(&format!("{:.2} {:.2} l\n", point.x, height - point.y));
                }
                if edit.points.len() == 1 {
                    out.push_str(&format!(
                        "{:.2} {:.2} l\n",
                        first.x + 0.1,
                        height - first.y
                    ));
                }
            }
            out.push_str("S Q\n");
            out
        }
        AnnotationKind::Rectangle => format!(
            "q {r:.3} {g:.3} {b:.3} RG {width:.2} w {:.2} {:.2} {:.2} {:.2} re S Q\n",
            rect.left,
            rect.bottom,
            rect.right - rect.left,
            rect.top - rect.bottom
        ),
        AnnotationKind::Circle => {
            let rx = (rect.right - rect.left) / 2.;
            let ry = (rect.top - rect.bottom) / 2.;
            let k = 0.552_284_8_f32;
            format!(
                "q {r:.3} {g:.3} {b:.3} RG {width:.2} w {:.2} {:.2} m {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c h S Q\n",
                cx, rect.top, cx + k * rx, rect.top, rect.right, cy + k * ry, rect.right, cy,
                rect.right, cy - k * ry, cx + k * rx, rect.bottom, cx, rect.bottom,
                cx - k * rx, rect.bottom, rect.left, cy - k * ry, rect.left, cy,
                rect.left, cy + k * ry, cx - k * rx, rect.top, cx, rect.top
            )
        }
        AnnotationKind::Line | AnnotationKind::Arrow => {
            let (start, end) = if edit.points.len() >= 2 {
                (
                    (edit.points[0].x, height - edit.points[0].y),
                    (edit.points[1].x, height - edit.points[1].y),
                )
            } else {
                (
                    (rect.left, (rect.bottom + rect.top) / 2.),
                    (rect.right, (rect.bottom + rect.top) / 2.),
                )
            };
            let (y0, y1) = (start.1, end.1);
            let mut out = format!(
                "q {r:.3} {g:.3} {b:.3} RG {width:.2} w {:.2} {:.2} m {:.2} {:.2} l S\n",
                start.0, y0, end.0, y1
            );
            if edit.kind == AnnotationKind::Arrow {
                let angle = (y1 - y0).atan2(end.0 - start.0);
                let head = (width * 4.0).max(8.0);
                for side in [-0.5f32, 0.5f32] {
                    let a = angle + std::f32::consts::PI + side;
                    out.push_str(&format!(
                        "{:.2} {:.2} m {:.2} {:.2} l S\n",
                        end.0,
                        y1,
                        end.0 + a.cos() * head,
                        y1 + a.sin() * head
                    ));
                }
            }
            out.push_str("Q\n");
            out
        }
        AnnotationKind::TextNote => build_note_icon(rect, (r, g, b)),
        AnnotationKind::Link => format!(
            "q 0.20 0.45 0.95 RG {width:.2} w {:.2} {:.2} {:.2} {:.2} re S Q\n",
            rect.left + 1.,
            rect.bottom + 1.,
            rect.right - rect.left - 2.,
            rect.top - rect.bottom - 2.
        ),
        AnnotationKind::Stamp => format!(
            "q {r:.3} {g:.3} {b:.3} rg {:.2} {:.2} {:.2} {:.2} re f q 1 1 1 rg {:.2} {:.2} 2 2 re f {:.2} {:.2} 2 2 re f Q Q\n",
            rect.left + 1.,
            rect.bottom + 1.,
            rect.right - rect.left - 2.,
            rect.top - rect.bottom - 2.,
            cx - 4.,
            cy,
            cx + 2.,
            cy
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{AnnotationEdit, AnnotationKind, MarkupStyle, MarkupSubtype, PageId};
    use std::path::Path;

    #[test]
    fn text_note_appearance_uses_markup_note_svg_path() {
        let edit = AnnotationEdit {
            page: PageId(0),
            kind: AnnotationKind::TextNote,
            rect: Rect::new(100.0, 100.0, 20.0, 20.0),
            points: Vec::new(),
            color: (1.0, 0.84, 0.0),
            opacity: 1.0,
            line_width: 1.0,
            contents: String::new(),
        };
        let pdf_rect = sys::FS_RECTF {
            left: 100.0,
            bottom: 672.0,
            right: 120.0,
            top: 692.0,
        };
        let ap = appearance_stream(&edit, &pdf_rect, 792.0);
        assert!(!ap.contains("1 1 1 rg"));
        assert!(!ap.contains("re f"));
        assert!(ap.contains("0 0 0 RG"));
        assert!(ap.contains("112.52 676.00 m"));
        assert!(ap.contains("106.00 684.50 m 113.00 684.50 l S"));
        assert!(ap.contains("106.00 680.50 m 115.00 680.50 l S"));
        assert!(ap.contains("h B"));
    }

    #[test]
    fn move_ink_annotation_preserves_stroke_color() {
        let runtime = arc_pdfium::PdfiumRuntime::init();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let document = runtime.open_document(&fixture).expect("open fixture");
        let page = document.page(PageId(0)).expect("page");
        let edit = AnnotationEdit {
            page: PageId(0),
            kind: AnnotationKind::Ink,
            rect: Rect::new(100.0, 100.0, 40.0, 20.0),
            points: vec![
                arc_pdf_model::Vec2::new(102.0, 110.0),
                arc_pdf_model::Vec2::new(138.0, 110.0),
            ],
            color: (1.0, 0.0, 0.0),
            opacity: 1.0,
            line_width: 2.0,
            contents: String::new(),
        };
        let index = create_annotation(&page, &edit).expect("create ink");
        let state = annotation_state_at(&page, index).expect("state before");
        assert_eq!(state.color, (1.0, 0.0, 0.0));
        let before = annotation_edit_at(&page, index).expect("edit before");
        assert_eq!(before.color, (1.0, 0.0, 0.0));
        move_ink_annotation(&page, index, 10.0, 5.0).expect("move ink");
        let state = annotation_state_at(&page, index).expect("state after");
        assert_eq!(state.color, (1.0, 0.0, 0.0));
        let after = annotation_edit_at(&page, index).expect("edit after");
        assert_eq!(after.color, (1.0, 0.0, 0.0));
    }

    #[test]
    fn update_annotation_can_convert_markup_subtype_and_color() {
        let runtime = arc_pdfium::PdfiumRuntime::init();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let document = runtime.open_document(&fixture).expect("open fixture");
        let page = document.page(PageId(0)).expect("page");
        let index = crate::create_text_markup(
            &page,
            MarkupStyle {
                subtype: MarkupSubtype::Highlight,
                color: (1.0, 1.0, 0.0),
            },
            &[Rect::new(72.0, 640.0, 120.0, 14.0)],
        )
        .expect("create markup");

        let mut state = annotation_state_at(&page, index).expect("annotation state");
        assert_eq!(state.subtype_raw, MarkupSubtype::Highlight.as_raw());
        state.subtype_raw = MarkupSubtype::Underline.as_raw();
        state.color = (0.0, 0.0, 1.0);
        update_annotation(&page, index, &state).expect("update annotation");

        let updated = annotation_state_at(&page, index).expect("updated state");
        assert_eq!(updated.subtype_raw, MarkupSubtype::Underline.as_raw());
        assert_eq!(updated.color, (0.0, 0.0, 1.0));
        assert_eq!(updated.index, index);
        assert_eq!(
            crate::annotation_snapshots(&document)[index].subtype,
            crate::AnnotationSubtype::Underline
        );
    }
}
