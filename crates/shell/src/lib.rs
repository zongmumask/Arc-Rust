//! Minimal GPUI views for the Arc PDF reader.

mod about;
mod ai_panel;
mod batch;
mod batch_window;
mod chrome;
mod context_menu;
mod edit_toolbar;
mod fillsign_toolbar;
mod i18n;
mod library;
mod markup_toolbar;
mod menu;
mod pdf_window;
mod platform;
mod scrollbar;
mod settings;
mod signature_library;
mod settings_window;
mod style;
mod tabbed_pdf_window;
mod text_markup_panel;
pub mod tooltip;
mod window_state;

pub const APP_NAME: &str = "Arc PDF";

#[cfg(target_os = "macos")]
pub use platform::set_dock_icon;
pub use library::{open_library_window, pdf_window_options, LibraryWindow};
pub use edit_toolbar::{EditTool, EditToolSelected, EditToolbar};
pub use fillsign_toolbar::{FillSignTool, FillSignToolSelected, FillSignToolbar};
pub use markup_toolbar::{MarkupStampSelected, MarkupTool, MarkupToolSelected, MarkupToolbar};
pub use menu::{bind_global_actions, set_menus, OpenRecentPath};
pub use pdf_window::{
    CancelTool, MarkupHighlight, MarkupNote, MarkupStrikeout, MarkupUnderline, PdfWindow, ReadTool,
    EditMode, Redo, Save, SaveStatus, TextTool, Undo,
};
pub use arc_pdf_library::recents::record as record_recent_document;
pub use style::{LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE};

/// Open a PDF window from a menu action (Open Recent), applying the persisted
/// default page zoom. Mirrors Swift `PDFViewController` init.
pub fn open_pdf_window_from_menu(path: std::path::PathBuf, cx: &mut gpui::App) {
    arc_pdf_library::recents::record(&path);
    tabbed_pdf_window::open_pdf(path, cx);
}
