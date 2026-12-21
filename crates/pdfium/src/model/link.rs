//! Send-safe link snapshots for hover cursor and click navigation.
//!
//! Mirrors Arc-macOS `ElementDetector`: web links detected from page text and
//! `/Link` annotations are both clickable. Links are kept out of the
//! annotation snapshot list (macOS `displayableSubtypeMask` excludes them)
//! and travel to the UI as plain data, never as live PDFium handles.

use crate::{with_pdfium, AnnotationSubtype, Document};
use arc_pdf_model::{PageId, Rect};
use arc_pdfium_sys as sys;

/// `PDFACTION_URI` from `fpdf_annot.h`.
const PDFACTION_URI: u64 = 3;

/// Where a link goes when activated. Mirrors Swift `LinkNavigationResult`.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// External URL, opened with the system browser (`NSWorkspace.open`).
    Uri(String),
    /// Page-local destination: 0-based page index and Y in PDF page space.
    Destination { page: usize, y: f32 },
}

/// Send-safe snapshot of one clickable link region.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkSnapshot {
    pub page: PageId,
    /// Rect in PDF page space (bottom-left origin), matching annotation rects.
    pub rect: Rect,
    pub target: LinkTarget,
}

/// Collect links on every page. Prefer `link_snapshots_for_pages` from the UI
/// path: `FPDF_LoadPage` reparses a page object graph and web-link detection
/// loads its text page, so scanning a whole document on open is expensive.
pub fn link_snapshots(document: &Document) -> Vec<LinkSnapshot> {
    let pages: Vec<PageId> = (0..document.page_count())
        .map(|index| PageId(index as u32))
        .collect();
    link_snapshots_for_pages(document, &pages)
}

/// Collect links only on the requested pages: web links first (macOS
/// `elementAt` checks them before annotations), then `/Link` annotations.
/// Caller runs this on the PDFium serial actor; the returned snapshots are
/// safe to send to the UI.
pub fn link_snapshots_for_pages(document: &Document, pages: &[PageId]) -> Vec<LinkSnapshot> {
    let mut result = Vec::new();
    for &id in pages {
        let Ok(page) = document.page(id) else {
            continue;
        };

        // Web links recognised in page text (FPDFLink_LoadWebLinks).
        if let Ok(text_page) = page.text_page() {
            if let Ok(web_links) = text_page.page_link() {
                for link_index in 0..web_links.count_web_links() {
                    let Some(url) = web_links.url(link_index) else {
                        continue;
                    };
                    let target = LinkTarget::Uri(url);
                    for rect_index in 0..web_links.rect_count(link_index) {
                        if let Some(rect) = web_links.rect(link_index, rect_index) {
                            result.push(LinkSnapshot {
                                page: id,
                                rect,
                                target: target.clone(),
                            });
                        }
                    }
                }
            }
        }

        // Link annotations (FPDFAnnot_GetLink -> action / destination).
        for annotation in page.annotations() {
            if annotation.subtype != AnnotationSubtype::Link {
                continue;
            }
            if let Some(target) = annotation_link_target(document, &annotation) {
                result.push(LinkSnapshot {
                    page: id,
                    rect: annotation.rect,
                    target,
                });
            }
        }
    }
    result
}

fn annotation_link_target(
    document: &Document,
    annotation: &crate::Annotation<'_>,
) -> Option<LinkTarget> {
    let link = with_pdfium(|| unsafe { sys::FPDFAnnot_GetLink(annotation.handle.as_ptr()) });
    if link.is_null() {
        return None;
    }

    // URI action: FPDFAction_GetURIPath, same two-pass read as PageLink::url.
    let action = with_pdfium(|| unsafe { sys::FPDFLink_GetAction(link) });
    if !action.is_null() {
        let action_type = with_pdfium(|| unsafe { sys::FPDFAction_GetType(action) });
        if action_type == PDFACTION_URI {
            let len = with_pdfium(|| unsafe {
                sys::FPDFAction_GetURIPath(document.handle(), action, std::ptr::null_mut(), 0)
            });
            if len > 0 {
                let mut units = vec![0u16; len as usize];
                let ok = with_pdfium(|| unsafe {
                    sys::FPDFAction_GetURIPath(
                        document.handle(),
                        action,
                        units.as_mut_ptr() as *mut std::ffi::c_void,
                        len,
                    )
                });
                if ok > 0 {
                    while units.last() == Some(&0) {
                        units.pop();
                    }
                    return Some(LinkTarget::Uri(String::from_utf16_lossy(&units)));
                }
            }
        }
    }

    // Destination: covers both /A GOTO and a direct /Dest (Swift FPDFLink).
    let dest = with_pdfium(|| unsafe { sys::FPDFLink_GetDest(document.handle(), link) });
    if !dest.is_null() {
        let page_index =
            with_pdfium(|| unsafe { sys::FPDFDest_GetDestPageIndex(document.handle(), dest) });
        if page_index >= 0 {
            let mut has_x = 0;
            let mut has_y = 0;
            let mut has_zoom = 0;
            let mut x = 0.0f32;
            let mut y = 0.0f32;
            let mut zoom = 0.0f32;
            with_pdfium(|| unsafe {
                sys::FPDFDest_GetLocationInPage(
                    dest,
                    &mut has_x,
                    &mut has_y,
                    &mut has_zoom,
                    &mut x,
                    &mut y,
                    &mut zoom,
                )
            });
            let _ = (has_x, has_y, has_zoom, x, zoom);
            return Some(LinkTarget::Destination {
                page: page_index as usize,
                y,
            });
        }
    }
    None
}
