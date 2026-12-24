use crate::annotation_state_at;
use arc_pdf_model::PageId;
use arc_pdfium::{
    with_pdfium, AnnotationSnapshot, AnnotationSubtype, Document,
    DISPLAYABLE_ANNOTATION_SUBTYPE_MASK,
};
use arc_pdfium_ext as ext;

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
        let Ok(page_size) = page.size() else {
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
                // `Annotation::rect` is PDF bottom-left; snapshots use top-left
                // page coordinates to match quads/links/hover hit testing.
                rect: arc_pdf_model::Rect::new(
                    annot.rect.origin.x,
                    page_size.height - annot.rect.origin.y - annot.rect.size.height,
                    annot.rect.size.width,
                    annot.rect.size.height,
                ),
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
                blend_mode: annot.appearance_blend_mode(),
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{annotation_state_at, create_text_markup};
    use arc_pdf_model::{MarkupStyle, MarkupSubtype, Rect};
    use arc_pdfium::PdfiumRuntime;
    use std::path::PathBuf;

    #[test]
    fn snapshot_rect_is_top_left_page_coordinates() {
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = PdfiumRuntime::init()
            .open_document(&fixture)
            .expect("open fixture");
        let page = doc.page(PageId(0)).expect("page 0");
        let quad = Rect::new(36.55, 35.16, 15.52, 6.97);
        create_text_markup(
            &page,
            MarkupStyle {
                subtype: MarkupSubtype::Highlight,
                color: (1.0, 0.0, 0.0),
            },
            &[quad],
        )
        .expect("create highlight");

        let state = annotation_state_at(&page, 0).expect("markup state");
        let snapshot = annotation_snapshots(&doc)
            .into_iter()
            .find(|item| item.page == PageId(0) && item.subtype == AnnotationSubtype::Highlight)
            .expect("highlight snapshot");
        assert!((snapshot.rect.origin.y - quad.origin.y).abs() < 0.01);
        assert!((snapshot.rect.origin.y - state.rect.origin.y).abs() < 0.01);
    }
}
