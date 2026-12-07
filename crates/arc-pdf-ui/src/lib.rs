//! Minimal GPUI views for the Arc PDF reader.

mod i18n;
mod library;
mod native_window;
#[cfg(target_os = "macos")]
mod native_app_icon;
#[cfg(target_os = "macos")]
mod native_sidebar;
mod pdf;
mod recents;
mod style;
mod text_markup_panel;
mod thumbnails;

#[cfg(target_os = "linux")]
mod window_icon;

#[cfg(target_os = "macos")]
pub use native_app_icon::set_dock_icon;
pub use library::{open_library_window, pdf_window_options, LibraryWindow};
#[cfg(target_os = "linux")]
pub use window_icon::window_icon;
pub use pdf::{CancelTool, PdfWindow, ReadTool, Save, SaveStatus, TextTool, WatermarkTool};
pub use recents::record as record_recent_document;
pub use style::{LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE};
