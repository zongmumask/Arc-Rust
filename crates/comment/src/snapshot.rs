//! Send-safe annotation snapshots for the UI/actor boundary.

use crate::annotation_state_at;
use arc_pdf_model::PageId;
use arc_pdfium::{
    with_pdfium, AnnotationSnapshot, AnnotationSubtype, Document,
    DISPLAYABLE_ANNOTATION_SUBTYPE_MASK,
};
use arc_pdfium_ext as ext;

/// Collect reading-only annotation snapshots across all pages.
///
/// Mirrors Arc-macOS `AnnotsViewController`: pages without a displayable
/// subtype never reach `FPDF_LoadPage`, which reparses the whole page object
/// graph. The original page-annotation index is preserved for edit lookups.
pub fn annotation_snapshots(document: &Document) -> Vec<AnnotationSnapshot> {
    let mut result = Vec::new();
    for index in 0..document.page_count() {
        let subtype_mask = with_pdfium(|| unsafe {
            ext::FPDFDoc_GetAnnotSubtypeMaskForPage(
                document.handle() as ext::FPDF_DOCUMENT,
                index as std::os::raw::c_int,
            )
        });
        if subtype_mask == u32::MAX || subtype_mask & DISPLAYABLE_ANNOTATION_SUBTYPE_MASK == 0 {
            continue;
        }
        let id = PageId(index as u32);
        let Ok(page) = document.page(id) else {
            continue;
        };
        for (index, annot) in page.annotations().into_iter().enumerate() {
            if !annot.subtype.is_listed() {
                continue;
            }
            let state = annotation_state_at(&page, index);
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
                "circle" | "rectangle" | "line" | "arrow" => shape_type.to_ascii_lowercase(),
                _ => match annot.subtype {
                    AnnotationSubtype::Square => "rectangle".into(),
                    AnnotationSubtype::Circle => "circle".into(),
                    AnnotationSubtype::Line if annot.has_arrowhead() => "arrow".into(),
                    AnnotationSubtype::Line => "line".into(),
                    _ => "rectangle".into(),
                },
            };
            result.push(AnnotationSnapshot {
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
