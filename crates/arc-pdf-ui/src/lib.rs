//! Minimal GPUI views for the Arc PDF reader.

mod i18n;
mod library;
#[cfg(target_os = "macos")]
mod native_sidebar;
mod pdf;
mod style;

pub use library::LibraryWindow;
pub use pdf::{CancelTool, PdfWindow, ReadTool, Save, SaveStatus, TextTool, WatermarkTool};
pub use style::{LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE};
