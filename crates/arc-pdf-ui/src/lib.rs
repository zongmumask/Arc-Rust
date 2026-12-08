//! Minimal GPUI views for the Arc PDF reader.

mod batch;
mod batch_window;
mod edit_toolbar;
mod fillsign_toolbar;
mod library;
mod markup_toolbar;
mod menu;
mod pdf_window;
mod recents;
mod style;
mod text_markup_panel;
mod thumbnails;

#[cfg(target_os = "linux")]
mod window_icon;

#[cfg(target_os = "macos")]
pub use arc_pdf_platform::set_dock_icon;
pub use library::{open_library_window, pdf_window_options, LibraryWindow};
pub use edit_toolbar::{EditTool, EditToolSelected, EditToolbar};
pub use fillsign_toolbar::{FillSignTool, FillSignToolSelected, FillSignToolbar};
pub use markup_toolbar::{MarkupStampSelected, MarkupTool, MarkupToolSelected, MarkupToolbar};
pub use menu::{bind_global_actions, set_menus};
#[cfg(target_os = "linux")]
pub use window_icon::window_icon;
pub use pdf_window::{
    CancelTool, MarkupHighlight, MarkupNote, MarkupStrikeout, MarkupUnderline, PdfWindow, ReadTool,
    EditMode, Redo, Save, SaveStatus, TextTool, Undo,
};
pub use recents::record as record_recent_document;
pub use style::{LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE};
