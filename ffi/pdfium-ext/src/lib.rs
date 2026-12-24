#![allow(non_upper_case_globals)]
#![allow(non_camel_case_types)]
#![allow(non_snake_case)]
#![allow(dead_code)]

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

// Keep the PDFium archive dependency explicit: consumers linking only this
// crate still need `libpdfium.a` for the internal symbols used by the C++
// extensions (and for the public C API types in the bindings).
use arc_pdfium_sys as _;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdfium_archive_is_linked() {
        // Calling the public API forces a link against libpdfium.a and
        // verifies the ext crate's archive dependency is live.
        unsafe { arc_pdfium_sys::FPDF_InitLibrary() };
        unsafe { arc_pdfium_sys::FPDF_DestroyLibrary() };
    }

    #[test]
    fn extension_symbols_are_linkable() {
        let symbols: [*const (); 3] = [
            FPDFAnnot_GetLineEndingStyle as *const (),
            FPDFExt_GetBookmarkCount as *const (),
            FPDF_FFLDrawWithMatrix as *const (),
        ];
        assert!(symbols.iter().all(|p| !p.is_null()));
    }
}
