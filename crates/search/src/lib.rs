//! Text extraction and search.

mod search;
mod snapshot;

pub use arc_pdfium::{Document, TextPage};
pub use search::search_page;
pub use snapshot::{TextMatch, TextSearchHit};
