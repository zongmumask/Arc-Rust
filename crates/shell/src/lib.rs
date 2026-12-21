//! Minimal GPUI views for the Arc PDF reader.
//!
//! View builders mirror Swift controllers: their parameter lists and payload
//! structs stay close to the original API, and some parity fields are not yet
//! wired into the Rust UI.
#![allow(dead_code)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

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
mod settings_window;
mod signature_library;
mod style;
mod tabbed_pdf_window;
mod text_markup_panel;
pub mod tooltip;
mod window_state;

pub const APP_NAME: &str = "Arc PDF";

pub use arc_pdf_library::recents::record as record_recent_document;
pub use edit_toolbar::{EditTool, EditToolSelected, EditToolbar};
pub use fillsign_toolbar::{FillSignTool, FillSignToolSelected, FillSignToolbar};
pub use library::{open_library_window, pdf_window_options, LibraryWindow};
pub use markup_toolbar::{MarkupStampSelected, MarkupTool, MarkupToolSelected, MarkupToolbar};
pub use menu::{
    bind_global_actions, set_menus, FirstPage, GoBack, GoForward, LastPage, NextPage,
    OpenRecentPath, PreviousPage, ScrollDown, ScrollUp,
};
pub use pdf_window::{
    CancelTool, EditMode, MarkupHighlight, MarkupNote, MarkupStrikeout, MarkupUnderline, PdfWindow,
    ReadTool, Redo, Save, SaveStatus, TextTool, Undo,
};
#[cfg(target_os = "macos")]
pub use platform::set_dock_icon;
pub use style::{LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE};

/// Open a PDF window from a menu action (Open Recent), applying the persisted
/// default page zoom. Mirrors Swift `PDFViewController` init.
pub fn open_pdf_window_from_menu(path: std::path::PathBuf, cx: &mut gpui::App) {
    arc_pdf_library::recents::record(&path);
    tabbed_pdf_window::open_pdf(path, cx);
}
