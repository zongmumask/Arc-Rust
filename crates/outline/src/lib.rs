//! PDF outline, user bookmarks and page links.

mod user_bookmarks;

pub use user_bookmarks::{read_user_bookmarks, toggle_user_bookmark};

pub use arc_pdfium::{Bookmark, Destination, OutlineNode, PageLink, UserBookmark};
