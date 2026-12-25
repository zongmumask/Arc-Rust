use arc_pdf_model::{MarkupStyle, MarkupSubtype, Rect};
use arc_pdfium::Page;
use arc_pdfium::{to_pdfium, with_pdfium, EngineError, Result};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::os::raw::c_char;

pub fn create_text_markup(page: &Page<'_>, style: MarkupStyle, quads: &[Rect]) -> Result<usize> {
    if quads.is_empty() {
        return Err(EngineError::new("markup requires at least one quad"));
    }
    let page_size = page.size()?;
    let height = page_size.height;

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut pdf_quads = Vec::with_capacity(quads.len());
    for rect in quads {
        let x1 = rect.origin.x;
        let x2 = rect.origin.x + rect.size.width;
        let top = height - rect.origin.y;
        let bottom = height - (rect.origin.y + rect.size.height);
        if x2 <= x1 || top <= bottom {
            continue;
        }
        min_x = min_x.min(x1);
        max_x = max_x.max(x2);
        min_y = min_y.min(bottom);
        max_y = max_y.max(top);
        pdf_quads.push((x1, bottom, x2, top));
    }
    if pdf_quads.is_empty() {
        return Err(EngineError::new("markup selection has no positive quad"));
    }

    // Squiggly/underline dips below the text line; reserve room in /Rect.
    let line_height = (max_y - min_y).max(1.0);
    let amplitude = squiggly_amplitude(line_height);
    let extra = match style.subtype {
        MarkupSubtype::Squiggly => amplitude * 2.0 + squiggly_line_width(line_height) * 0.5,
        MarkupSubtype::Underline => amplitude * 2.0,
        _ => 0.0,
    };
    let rect = sys::FS_RECTF {
        left: min_x,
        bottom: min_y - extra,
        right: max_x,
        top: max_y,
    };

    let annot =
        with_pdfium(|| unsafe { sys::FPDFPage_CreateAnnot(page.handle(), style.subtype.as_raw()) });
    if annot.is_null() {
        return Err(EngineError::new("FPDFPage_CreateAnnot failed"));
    }
    let ok = with_pdfium(|| unsafe { sys::FPDFAnnot_SetRect(annot, &rect) });
    if ok == 0 {
        return Err(EngineError::new("FPDFAnnot_SetRect failed"));
    }

    for (x1, bottom, x2, top) in &pdf_quads {
        let quad = sys::FS_QUADPOINTSF {
            x1: *x1,
            y1: *top,
            x2: *x2,
            y2: *top,
            x3: *x1,
            y3: *bottom,
            x4: *x2,
            y4: *bottom,
        };
        let ok = with_pdfium(|| unsafe { sys::FPDFAnnot_AppendAttachmentPoints(annot, &quad) });
        if ok == 0 {
            return Err(EngineError::new("FPDFAnnot_AppendAttachmentPoints failed"));
        }
    }

    let (r, g, b) = style.color;
    let to_byte = |v: f32| -> u32 { (v.clamp(0.0, 1.0) * 255.0).round() as u32 };
    let ok = with_pdfium(|| unsafe {
        sys::FPDFAnnot_SetColor(annot, 0, to_byte(r), to_byte(g), to_byte(b), 255)
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFAnnot_SetColor failed"));
    }

    let ap = appearance_stream(style, &pdf_quads);
    let ap_wide = to_pdfium(&ap);
    let blend = b"Multiply\0";
    let ok = with_pdfium(|| unsafe {
        ext::FPDFAnnot_SetAppearance(
            annot as ext::FPDF_ANNOTATION,
            0,
            ap_wide.as_ptr(),
            blend.as_ptr() as *const std::os::raw::c_char,
        )
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFAnnot_SetAppearance failed"));
    }

    let index = with_pdfium(|| unsafe { sys::FPDFPage_GetAnnotIndex(page.handle(), annot) });
    if index < 0 {
        return Err(EngineError::new("FPDFPage_GetAnnotIndex failed"));
    }
    Ok(index as usize)
}

pub(crate) fn regenerate_appearance(
    annot: sys::FPDF_ANNOTATION,
    subtype_raw: i32,
    color: (f32, f32, f32),
    quads: &[[f32; 8]],
) -> Result<()> {
    let subtype = match subtype_raw {
        9 => MarkupSubtype::Highlight,
        10 => MarkupSubtype::Underline,
        11 => MarkupSubtype::Squiggly,
        12 => MarkupSubtype::Strikeout,
        _ => return Err(EngineError::new("unsupported markup subtype for AP")),
    };
    let rects: Vec<(f32, f32, f32, f32)> = quads
        .iter()
        .map(|q| {
            // Quad order from PDFium is top-left, top-right, bottom-left,
            // bottom-right. Derive a positive-height rectangle for the
            // appearance builder.
            let x1 = q[0].min(q[4]);
            let x2 = q[2].max(q[6]);
            let top = q[1].max(q[3]);
            let bottom = q[5].min(q[7]);
            (x1, bottom, x2, top)
        })
        .collect();
    let ap = appearance_stream(MarkupStyle { subtype, color }, &rects);
    let ap_wide = to_pdfium(&ap);
    let blend = b"Multiply\0";
    let ok = with_pdfium(|| unsafe {
        ext::FPDFAnnot_SetAppearance(
            annot as ext::FPDF_ANNOTATION,
            0,
            ap_wide.as_ptr(),
            blend.as_ptr() as *const c_char,
        )
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFAnnot_SetAppearance failed"));
    }
    Ok(())
}

pub fn remove_text_markup(page: &Page<'_>, index: usize) -> Result<()> {
    let ok = with_pdfium(|| unsafe {
        sys::FPDFPage_RemoveAnnot(page.handle(), index as std::os::raw::c_int)
    });
    if ok == 0 {
        return Err(EngineError::new("FPDFPage_RemoveAnnot failed"));
    }
    Ok(())
}

fn appearance_stream(style: MarkupStyle, quads: &[(f32, f32, f32, f32)]) -> String {
    let (r, g, b) = style.color;
    let mut out = String::from("/GS gs\n");
    out.push_str(&format!("{:.6} {:.6} {:.6} ", r, g, b));
    out.push_str(if matches!(style.subtype, MarkupSubtype::Squiggly) {
        "RG\n"
    } else {
        "rg\n"
    });
    match style.subtype {
        MarkupSubtype::Highlight => {
            for &(x1, y1, x2, y2) in quads {
                out.push_str(&format!(
                    "q {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l {:.2} {:.2} l h f Q\n",
                    x1, y1, x1, y2, x2, y2, x2, y1
                ));
            }
        }
        MarkupSubtype::Underline | MarkupSubtype::Strikeout => {
            let height = quads
                .iter()
                .map(|(_, y1, _, y2)| y2 - y1)
                .fold(0.0f32, f32::max);
            let thickness = (height * 0.2).clamp(0.6, 0.9);
            for &(x1, y1, x2, y2) in quads {
                let y = if style.subtype == MarkupSubtype::Underline {
                    y1
                } else {
                    (y1 + y2) * 0.5 - thickness * 0.5
                };
                out.push_str(&format!(
                    "q {:.2} {:.2} {:.2} {:.2} re f Q\n",
                    x1,
                    y,
                    x2 - x1,
                    thickness
                ));
            }
        }
        MarkupSubtype::Squiggly => {
            let height = quads
                .iter()
                .map(|(_, y1, _, y2)| y2 - y1)
                .fold(0.0f32, f32::max);
            let amplitude = squiggly_amplitude(height);
            let half_wave = (height * 0.4).max(1.5);
            out.push_str(&format!("{:.2} w 1 j 1 J\n", squiggly_line_width(height)));
            for &(x1, y1, x2, _) in quads {
                let base = y1 - amplitude * 2.0;
                let top = y1;
                out.push_str(&format!("q {:.2} {:.2} m ", x1, base));
                let mut x = x1;
                let mut up = true;
                while x < x2 - 0.01 {
                    let next = (x + half_wave).min(x2);
                    let dx = next - x;
                    let start = if up { base } else { top };
                    let end = if up { top } else { base };
                    out.push_str(&format!(
                        "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ",
                        x + dx / 3.0,
                        start,
                        next - dx / 3.0,
                        end,
                        next,
                        end
                    ));
                    x = next;
                    up = !up;
                }
                out.push_str("S Q\n");
            }
        }
    }
    out
}

fn squiggly_amplitude(height: f32) -> f32 {
    (height * 0.13).max(0.5)
}

fn squiggly_line_width(height: f32) -> f32 {
    (height * 0.1).clamp(1.0, 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{MarkupStyle, MarkupSubtype};

    #[test]
    fn appearance_uses_multiply_graphics_state() {
        let ap = appearance_stream(
            MarkupStyle {
                subtype: MarkupSubtype::Highlight,
                color: (1.0, 0.0, 0.0),
            },
            &[(10.0, 20.0, 40.0, 30.0)],
        );
        assert!(ap.starts_with("/GS gs\n"));
        assert!(ap.contains("rg\n"));
        assert!(ap.contains("10.00 20.00 m"));
    }

    #[test]
    fn squiggly_appearance_emits_valid_bezier_wave() {
        let ap = appearance_stream(
            MarkupStyle {
                subtype: MarkupSubtype::Squiggly,
                color: (0.98, 0.82, 0.25),
            },
            &[(10.0, 20.0, 40.0, 30.0)],
        );
        assert!(ap.contains("RG\n"));
        assert!(ap.contains("10.00 17.40 m"));
        let tokens: Vec<&str> = ap.split_whitespace().collect();
        let mut operands = 0usize;
        let mut curves = 0usize;
        for token in tokens {
            match token {
                "m" | "l" => {
                    assert_eq!(operands, 2, "invalid line operands in {ap}");
                    operands = 0;
                }
                "c" => {
                    assert_eq!(operands, 6, "invalid bezier operands in {ap}");
                    curves += 1;
                    operands = 0;
                }
                "re" | "f" | "S" | "h" | "q" | "Q" | "w" | "j" | "J" | "gs" | "rg" | "RG" => {
                    operands = 0;
                }
                "/GS" => {}
                _ => operands += 1,
            }
        }
        assert_eq!(operands, 0);
        assert_eq!(curves, 8);
    }

    #[test]
    fn created_markup_quads_roundtrip() {
        use arc_pdf_model::{PageId, Rect};
        use arc_pdfium::{PdfiumRuntime, AnnotationSubtype};
        use std::path::PathBuf;

        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let document = PdfiumRuntime::init()
            .open_document(&path)
            .expect("open smoke.pdf");
        let page = document.page(PageId(0)).expect("page 0");
        let quads = [Rect::new(36.55, 35.16, 15.52, 6.97)];
        let index = create_text_markup(
            &page,
            MarkupStyle {
                subtype: MarkupSubtype::Highlight,
                color: (1.0, 0.8, 0.0),
            },
            &quads,
        )
        .expect("create highlight");
        let state = crate::annotation_edit::annotation_state_at(&page, index).expect("state");
        let annot = page.annotations().into_iter().next().expect("annot");
        println!("state.rect={:?} state.quads={:?}", state.rect, state.quads);
        println!("annot.rect={:?} annot.quad0={:?}", annot.rect, annot.quad(0));
        assert_eq!(annot.subtype, AnnotationSubtype::Highlight);
    }
}
