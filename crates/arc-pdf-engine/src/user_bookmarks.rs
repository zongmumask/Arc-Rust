//! Reader for the "My Bookmarks" outline group.
//!
//! All FPDF calls stay inside the crate's serial boundary; only owned,
//! sendable records leave this module.

use super::{serial, wide, Document, UserBookmark};
use arc_pdf_core::PageId;
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::ptr::NonNull;

const GROUP_TITLE: &str = "My Bookmarks";

fn title_of(handle: sys::FPDF_BOOKMARK) -> String {
    let len = unsafe { sys::FPDFBookmark_GetTitle(handle, std::ptr::null_mut(), 0) };
    let mut units = vec![0u16; len as usize / 2];
    if !units.is_empty() {
        unsafe {
            sys::FPDFBookmark_GetTitle(
                handle,
                units.as_mut_ptr() as *mut std::os::raw::c_void,
                len,
            );
        }
    }
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

pub(crate) fn read(document: &Document) -> Vec<UserBookmark> {
    serial::with_pdfium(|| {
        let mut group = None;
        let mut child = unsafe { sys::FPDFBookmark_GetFirstChild(document.handle.as_ptr(), std::ptr::null_mut()) };
        while let Some(handle) = NonNull::new(child) {
            if title_of(handle.as_ptr()) == GROUP_TITLE {
                group = Some(handle);
                break;
            }
            child = unsafe {
                sys::FPDFBookmark_GetNextSibling(document.handle.as_ptr(), handle.as_ptr())
            };
        }
        let Some(group) = group else {
            return Vec::new();
        };
        let mut result = Vec::new();
        let mut item = unsafe { sys::FPDFBookmark_GetFirstChild(document.handle.as_ptr(), group.as_ptr()) };
        while let Some(handle) = NonNull::new(item) {
            let title = title_of(handle.as_ptr());
            let dest = unsafe { sys::FPDFBookmark_GetDest(document.handle.as_ptr(), handle.as_ptr()) };
            let (page, top_y) = NonNull::new(dest)
                .map(|dest| {
                    let index = unsafe {
                        sys::FPDFDest_GetDestPageIndex(document.handle.as_ptr(), dest.as_ptr())
                    };
                    let mut has_x = 0;
                    let mut has_y = 0;
                    let mut has_zoom = 0;
                    let mut x = -1.0;
                    let mut y = -1.0;
                    let mut zoom = -1.0;
                    unsafe {
                        sys::FPDFDest_GetLocationInPage(
                            dest.as_ptr(),
                            &mut has_x,
                            &mut has_y,
                            &mut has_zoom,
                            &mut x,
                            &mut y,
                            &mut zoom,
                        );
                    }
                    (
                        if index >= 0 { Some(PageId(index as u32)) } else { None },
                        if has_y != 0 { y } else { -1.0 },
                    )
                })
                .unwrap_or((None, -1.0));
            result.push(UserBookmark { title, page, top_y });
            item = unsafe {
                sys::FPDFBookmark_GetNextSibling(document.handle.as_ptr(), handle.as_ptr())
            };
        }
        result
    })
}

fn group_handle(document: &Document) -> Option<NonNull<sys::fpdf_bookmark_t__>> {
    let doc = document.handle.as_ptr();
    let mut child = unsafe { sys::FPDFBookmark_GetFirstChild(doc, std::ptr::null_mut()) };
    while let Some(handle) = NonNull::new(child) {
        if title_of(handle.as_ptr()) == GROUP_TITLE {
            return Some(handle);
        }
        child = unsafe { sys::FPDFBookmark_GetNextSibling(doc, handle.as_ptr()) };
    }
    None
}

fn bookmark_page(document: &Document, handle: sys::FPDF_BOOKMARK) -> Option<usize> {
    let dest = unsafe { sys::FPDFBookmark_GetDest(document.handle.as_ptr(), handle) };
    NonNull::new(dest).and_then(|dest| {
        let index = unsafe {
            sys::FPDFDest_GetDestPageIndex(document.handle.as_ptr(), dest.as_ptr())
        };
        (index >= 0).then_some(index as usize)
    })
}

/// Add or remove a bookmark on `page`, mirroring macOS `toggleUserBookmark`.
/// Returns the new bookmarked state.
pub(crate) fn toggle(document: &Document, page: usize, title: &str, top_y: f32) -> bool {
    serial::with_pdfium(|| {
        let doc = document.handle.as_ptr() as ext::FPDF_DOCUMENT;
        let group = match group_handle(document) {
            Some(handle) => handle.as_ptr(),
            None => {
                let group_title = wide::to_pdfium(GROUP_TITLE);
                unsafe {
                    ext::FPDFExt_CreateBookmark(
                        doc,
                        group_title.as_ptr(),
                        -1,
                        -1.0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    ) as sys::FPDF_BOOKMARK
                }
            }
        };
        if group.is_null() {
            return false;
        }

        let mut item = unsafe {
            sys::FPDFBookmark_GetFirstChild(document.handle.as_ptr(), group)
        };
        while let Some(handle) = NonNull::new(item) {
            if bookmark_page(document, handle.as_ptr()) == Some(page) {
                let removed = unsafe {
                    ext::FPDFExt_DeleteBookmark(doc, handle.as_ptr() as ext::FPDF_BOOKMARK)
                };
                return removed == 0;
            }
            item = unsafe {
                sys::FPDFBookmark_GetNextSibling(document.handle.as_ptr(), handle.as_ptr())
            };
        }

        let title_wide = wide::to_pdfium(title);
        let created = unsafe {
            ext::FPDFExt_CreateBookmark(
                doc,
                title_wide.as_ptr(),
                page as std::os::raw::c_int,
                top_y as f64,
                group as ext::FPDF_BOOKMARK,
                std::ptr::null_mut(),
            )
        };
        !created.is_null()
    })
}
