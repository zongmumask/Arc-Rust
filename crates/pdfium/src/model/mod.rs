//! PDFium handle wrappers. Every type here owns or borrows an FPDF handle and
//! must be accessed through the crate's serial domain.

pub(crate) mod annotation;
pub(crate) mod bookmark;
pub(crate) mod document;
pub(crate) mod form;
pub(crate) mod layer;
pub(crate) mod link;
pub(crate) mod page;
pub(crate) mod page_link;
pub(crate) mod page_object;
pub(crate) mod text_page;
