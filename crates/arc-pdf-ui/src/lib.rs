//! Minimal GPUI views for the Arc PDF reader.

use gpui::AppContext;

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
mod recents;
mod scrollbar;
mod settings;
mod settings_window;
mod style;
mod text_markup_panel;
mod thumbnails;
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
pub use recents::record as record_recent_document;
pub use style::{LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE};

/// Open a PDF window from a menu action (Open Recent), applying the persisted
/// default page zoom. Mirrors Swift `PDFViewController` init.
pub fn open_pdf_window_from_menu(path: std::path::PathBuf, cx: &mut gpui::App) {
    recents::record(&path);
    let zoom = settings::default_page_zoom();
    cx.open_window(library::pdf_window_options(cx), |window, cx| {
        let view = cx.new(|cx| {
            let mut view = pdf_window::PdfWindow::new(path.clone(), cx);
            view.apply_default_zoom(zoom, cx);
            view
        });
        view.update(cx, |view, cx| view.observe_window_bounds(window, cx));
        view
    })
    .ok();
}

trait PdfWindowExt: Sized {
    fn apply_default_zoom(&mut self, zoom: settings::DefaultPageZoom, cx: &mut gpui::Context<Self>);
}

impl PdfWindowExt for pdf_window::PdfWindow {
    fn apply_default_zoom(&mut self, zoom: settings::DefaultPageZoom, cx: &mut gpui::Context<Self>) {
        match zoom {
            settings::DefaultPageZoom::FitWidth => {
                self.reader.update(cx, |reader, cx| reader.set_fit_width(cx));
            }
            settings::DefaultPageZoom::FitPage => {
                self.reader.update(cx, |reader, cx| reader.set_fit_page(cx));
            }
        }
    }
}
