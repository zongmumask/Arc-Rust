//! Reader for the "My Bookmarks" outline group.
//!
//! All FPDF calls stay inside the crate's serial boundary; only owned,
//! sendable records leave this module.

use super::{serial, Document, UserBookmark};
use arc_pdf_core::PageId;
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
