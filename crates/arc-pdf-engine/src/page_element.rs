//! Send-safe editable page elements, ported from Swift `EditableElement`.
//!
//! Mirrors `EditableElementDetector.computeAllElements`: paragraphs, images,
//! vector paths and link annotations. Elements carry page-view space
//! (top-left origin) rectangles so the UI never has to touch PDFium handles.

use super::{
    serial, AnnotationSnapshot, AnnotationSubtype, ObjectMatrix, Page, ParagraphSnapshot, Result,
};
use arc_pdf_core::{PageId, Rect, Vec2};
use arc_pdfium_sys as sys;
use std::ptr::NonNull;

#[derive(Clone, Debug, PartialEq)]
pub enum PageElementKind {
    Paragraph(ParagraphSnapshot),
    Image {
        matrix: ObjectMatrix,
    },
    Vector {
        matrix: ObjectMatrix,
        fill_color: Option<(u32, u32, u32, u32)>,
        stroke_color: Option<(u32, u32, u32, u32)>,
    },
    Link {
        annotation_index: usize,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageElement {
    pub page: PageId,
    /// Page-object index for content elements, annotation index for links.
    pub index: usize,
    pub rect: Rect,
    pub kind: PageElementKind,
}

fn top_left_rect(bounds: Rect, page_height: f32) -> Rect {
    Rect::new(
        bounds.origin.x,
        page_height - bounds.origin.y - bounds.size.height,
        bounds.size.width,
        bounds.size.height,
    )
}

/// Extract every editable element of one page. `link_annotations` is the
/// document-level annotation snapshot filtered to this page by the caller,
/// matching Swift's main-thread annotation snapshot before the PDFium hop.
pub fn extract_page_elements(
    page: &Page<'_>,
    link_annotations: &[AnnotationSnapshot],
) -> Result<Vec<PageElement>> {
    let page_height = page.size()?.height;
    let mut elements = Vec::new();

    for paragraph in super::paragraphs_in(page)? {
        elements.push(PageElement {
            page: paragraph.page,
            index: paragraph.start,
            rect: paragraph.rect,
            kind: PageElementKind::Paragraph(paragraph),
        });
    }

    let count = serial::with_pdfium(|| unsafe {
        sys::FPDFPage_CountObjects(page.handle.as_ptr())
    })
    .max(0) as usize;
    for index in 0..count {
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_GetObject(page.handle.as_ptr(), index as i32)
        });
        let Some(handle) = NonNull::new(handle) else {
            continue;
        };
        let object = super::PageObject::load(handle);
        let kind = match object.object_type() as u32 {
            sys::FPDF_PAGEOBJ_IMAGE => {
                let Some(bounds) = object.bounds() else {
                    continue;
                };
                PageElementKind::Image {
                    matrix: object.matrix().into(),
                }
                .with_rect(top_left_rect(bounds, page_height))
            }
            sys::FPDF_PAGEOBJ_PATH => {
                let Some(bounds) = object.bounds() else {
                    continue;
                };
                if bounds.size.width.abs() < f32::EPSILON
                    && bounds.size.height.abs() < f32::EPSILON
                {
                    continue;
                }
                let mut fill_mode = 0i32;
                let mut stroked = 0i32;
                let visible = serial::with_pdfium(|| unsafe {
                    sys::FPDFPath_GetDrawMode(
                        handle.as_ptr(),
                        &mut fill_mode,
                        &mut stroked,
                    )
                });
                if visible == 0 || (fill_mode == 0 && stroked == 0) {
                    continue;
                }
                PageElementKind::Vector {
                    matrix: object.matrix().into(),
                    fill_color: object.fill_color(),
                    stroke_color: object.stroke_color(),
                }
                .with_rect(top_left_rect(bounds, page_height))
            }
            _ => continue,
        };
        let (rect, kind) = kind;
        elements.push(PageElement {
            page: page.id(),
            index,
            rect,
            kind,
        });
    }

    for annotation in link_annotations
        .iter()
        .filter(|candidate| candidate.subtype == AnnotationSubtype::Link)
    {
        elements.push(PageElement {
            page: annotation.page,
            index: annotation.index,
            rect: top_left_rect(annotation.rect, page_height),
            kind: PageElementKind::Link {
                annotation_index: annotation.index,
            },
        });
    }

    Ok(elements)
}

impl PageElementKind {
    /// Helper used while building an element: attach the already converted
    /// page-view rectangle to a kind that does not carry one itself.
    fn with_rect(self, rect: Rect) -> (Rect, Self) {
        (rect, self)
    }
}

/// Swift `EditableElementDetector.elementAt`: links first (their anchor text
/// must not be mistaken for a paragraph), then the first paragraph/image hit,
/// then the front-most vector path.
pub fn element_at(elements: &[PageElement], point: Vec2) -> Option<PageElement> {
    for element in elements {
        if matches!(element.kind, PageElementKind::Link { .. })
            && contains(element.rect, point)
        {
            return Some(element.clone());
        }
    }
    let mut front_vector = None;
    for element in elements {
        if !contains(element.rect, point) {
            continue;
        }
        match element.kind {
            PageElementKind::Paragraph(_) | PageElementKind::Image { .. } => {
                return Some(element.clone());
            }
            PageElementKind::Vector { .. } => front_vector = Some(element.clone()),
            PageElementKind::Link { .. } => {}
        }
    }
    front_vector
}

fn contains(rect: Rect, point: Vec2) -> bool {
    point.x >= rect.origin.x
        && point.x <= rect.origin.x + rect.size.width
        && point.y >= rect.origin.y
        && point.y <= rect.origin.y + rect.size.height
}
