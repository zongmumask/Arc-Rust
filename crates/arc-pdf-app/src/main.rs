mod logger;

use arc_pdf_ui::{CancelTool, Redo, Save, Undo};
use gpui::*;
use std::path::PathBuf;

fn main() {
    logger::init();
    let app = gpui_platform::application();
    let initial_pdf = std::env::args().nth(1).map(PathBuf::from).filter(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    });

    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_library(cx);
        }
    });

    // Arc-macOS AppDelegate: the Library is the launch window unless the app
    // was opened with a file. quiet-md main.rs: open the workspace window
    // from `app.run` with configured titlebar/min-size options.
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        arc_pdf_ui::set_dock_icon();
        // Native macOS menu bar and App-level action handlers. Registering
        // Undo/Redo globally (quiet-md style) avoids the action being lost
        // when a child view holds focus.
        arc_pdf_ui::set_menus(cx);
        arc_pdf_ui::bind_global_actions(cx);
        // Global PDF actions: key bindings dispatch into PdfWindow's
        // on_action listeners; the window key handler remains a fallback.
        let (save_key, undo_key, redo_key) = if cfg!(target_os = "macos") {
            ("cmd-s", "cmd-z", "cmd-shift-z")
        } else {
            ("ctrl-s", "ctrl-z", "ctrl-shift-z")
        };
        cx.bind_keys([
            KeyBinding::new(save_key, Save, None),
            KeyBinding::new(undo_key, Undo, Some("pdf")),
            KeyBinding::new(redo_key, Redo, Some("pdf")),
            KeyBinding::new("escape", CancelTool, Some("pdf")),
        ]);
    if let Some(path) = initial_pdf.clone() {
            arc_pdf_ui::open_pdf_window_from_menu(path, cx);
        } else {
            open_library(cx);
        }
    });
}

fn open_library(cx: &mut App) {
    arc_pdf_ui::open_library_window(cx);
}
