//! Generic drawing-annotation creation/removal and read-back.
//!
//! Mirrors Swift's `InkDrawingSession`, `ShapeDrawingSession`,
//! `StickyNoteTool` and `EmojiStickerTool`: the tool only supplies a
//! send-safe snapshot, this module writes the PDFium annotation and a
//! hand-built appearance stream, and undo/redo replay uses the same snapshot.

use super::{serial, wide, EngineError, Page, Result};
use arc_pdf_core::{AnnotationEdit, AnnotationKind};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::os::raw::c_char;

const SHAPE_TYPE_KEY: &[u8] = b"QLShapeType\0";

/// Create one drawing annotation and return its index on the page.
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

    let annot = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), raw.value())
    });
    if annot.is_null() {
        return Err(EngineError::new("FPDFPage_CreateAnnot failed"));
    }
    if serial::with_pdfium(|| unsafe { sys::FPDFAnnot_SetRect(annot, &pdf_rect) }) == 0 {
        return Err(EngineError::new("FPDFAnnot_SetRect failed"));
    }

    let (r, g, b) = edit.color;
    let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let alpha = (edit.opacity.clamp(0.05, 1.0) * 255.0).round() as u32;
    if serial::with_pdfium(|| unsafe {
        sys::FPDFAnnot_SetColor(annot, 0, to_byte(r), to_byte(g), to_byte(b), alpha)
    }) == 0
    {
        return Err(EngineError::new("FPDFAnnot_SetColor failed"));
    }
    serial::with_pdfium(|| unsafe { sys::FPDFAnnot_SetBorder(annot, 0.0, 0.0, edit.line_width) });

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
            serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_AddInkStroke(annot, pdf_points.as_ptr(), pdf_points.len())
            });
        }
    }

    if !edit.contents.is_empty() {
        let value = wide::to_pdfium(&edit.contents);
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_SetStringValue(
                annot,
                b"Contents\0".as_ptr() as *const std::os::raw::c_char,
                value.as_ptr(),
            )
        });
    }
    if matches!(
        edit.kind,
        AnnotationKind::Rectangle
            | AnnotationKind::Circle
            | AnnotationKind::Line
            | AnnotationKind::Arrow
    ) {
        let type_value = wide::to_pdfium(edit.kind.label());
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_SetStringValue(
                annot,
                SHAPE_TYPE_KEY.as_ptr() as *const std::os::raw::c_char,
                type_value.as_ptr(),
            )
        });
    }

    let ap = appearance_stream(edit, &pdf_rect, height);
    let ap_wide = wide::to_pdfium(&ap);
    let blend = b"Normal\0";
    if serial::with_pdfium(|| unsafe {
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

    let index = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnotIndex(page.handle.as_ptr(), annot)
    });
    if index < 0 {
        return Err(EngineError::new("FPDFPage_GetAnnotIndex failed"));
    }
    Ok(index as usize)
}

/// Remove one annotation. Symmetric with `create_annotation` for undo/redo.
pub fn remove_annotation(page: &Page<'_>, index: usize) -> Result<()> {
    let ok = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_RemoveAnnot(page.handle.as_ptr(), index as std::os::raw::c_int)
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFPage_RemoveAnnot failed"));
    }
    Ok(())
}

/// Read back enough state to recreate an annotation. Used by the eraser so a
/// whole drag is one reversible command.
pub fn annotation_edit_at(page: &Page<'_>, index: usize) -> Option<AnnotationEdit> {
    let annot = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_GetAnnot(page.handle.as_ptr(), index as std::os::raw::c_int)
    });
    if annot.is_null() {
        return None;
    }
    let subtype = AnnotationSubtypeLocal::from_raw(serial::with_pdfium(|| unsafe {
        sys::FPDFAnnot_GetSubtype(annot)
    }) as i32);
    let height = page.size().ok()?.height;
    let mut pdf_rect = sys::FS_RECTF {
        left: 0.,
        bottom: 0.,
        right: 0.,
        top: 0.,
    };
    if serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetRect(annot, &mut pdf_rect) }) == 0 {
        return None;
    }
    let mut r = 0u32;
    let mut g = 0u32;
    let mut b = 0u32;
    let mut a = 255u32;
    serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetColor(annot, 0, &mut r, &mut g, &mut b, &mut a) });
    let mut hr = 0f32;
    let mut vr = 0f32;
    let mut line_width = 1f32;
    serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetBorder(annot, &mut hr, &mut vr, &mut line_width) });
    let contents = read_string(annot, b"Contents\0");
    let shape_type = read_string(annot, SHAPE_TYPE_KEY);

    let mut points = Vec::new();
    if subtype == AnnotationSubtypeLocal::Ink {
        let count = serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetInkListCount(annot) });
        for path in 0..count {
            let len = serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetInkListPath(annot, path, std::ptr::null_mut(), 0)
            });
            if len == 0 {
                continue;
            }
            let mut buffer = vec![sys::FS_POINTF { x: 0., y: 0. }; len as usize];
            let read = serial::with_pdfium(|| unsafe {
                sys::FPDFAnnot_GetInkListPath(annot, path, buffer.as_mut_ptr(), len)
            });
            points.extend(buffer.into_iter().take(read as usize).map(|p| {
                arc_pdf_core::Vec2::new(p.x, height - p.y)
            }));
        }
    } else if subtype == AnnotationSubtypeLocal::Line {
        let mut start = sys::FS_POINTF { x: 0., y: 0. };
        let mut end = sys::FS_POINTF { x: 0., y: 0. };
        if serial::with_pdfium(|| unsafe { sys::FPDFAnnot_GetLine(annot, &mut start, &mut end) }) != 0
        {
            points = vec![
                arc_pdf_core::Vec2::new(start.x, height - start.y),
                arc_pdf_core::Vec2::new(end.x, height - end.y),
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
        rect: arc_pdf_core::Rect::new(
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

fn read_string(annot: sys::FPDF_ANNOTATION, key: &[u8]) -> String {
    let len = serial::with_pdfium(|| unsafe {
        sys::FPDFAnnot_GetStringValue(annot, key.as_ptr() as *const std::os::raw::c_char, std::ptr::null_mut(), 0)
    });
    if len <= 1 {
        return String::new();
    }
    let mut buffer = vec![0u16; len as usize];
    serial::with_pdfium(|| unsafe {
        sys::FPDFAnnot_GetStringValue(annot, key.as_ptr() as *const std::os::raw::c_char, buffer.as_mut_ptr(), len)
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
            let k = 0.5522847498;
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
        AnnotationKind::TextNote => format!(
            "q 0.95 0.82 0.20 rg {:.2} {:.2} {:.2} {:.2} re f q 1 1 1 rg {:.2} {:.2} {:.2} {:.2} re f Q Q\n",
            rect.left + 1.,
            rect.bottom + 1.,
            rect.right - rect.left - 2.,
            rect.top - rect.bottom - 2.,
            cx - 0.8,
            cy - 5.,
            1.6,
            10.
        ),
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
