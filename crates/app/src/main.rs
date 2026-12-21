mod logger;

use arc_pdf_shell::{
    CancelTool, FirstPage, GoBack, GoForward, LastPage, NextPage, PreviousPage, Redo, Save, Undo,
};
use gpui::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn main() {
    logger::init();
    let app = gpui_platform::application();
    let initial_pdf = std::env::args().nth(1).map(PathBuf::from).filter(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    });
    let initial_pdf_canonical = initial_pdf
        .as_ref()
        .and_then(|path| std::fs::canonicalize(path).ok());

    // macOS sends Finder "Open With" and files dropped on the Dock icon to
    // application:openURLs:. The vendored GPUI delegate emits file:// URLs.
    let skip_initial = initial_pdf_canonical.clone();
    app.on_open_urls(move |urls, cx| open_pdf_urls(urls, cx, skip_initial.as_deref()));

    app.on_reopen(|cx| {
        cx.spawn(async |cx| {
            // A Finder/Dock file open can arrive together with reopen; let it
            // create the PDF window first, then fall back to the Library.
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            cx.update(|cx| {
                if cx.windows().is_empty() {
                    open_library(cx);
                }
            });
        })
        .detach();
    });

    // Arc-macOS AppDelegate: the Library is the launch window unless the app
    // was opened with a file. quiet-md main.rs: open the workspace window
    // from `app.run` with configured titlebar/min-size options.
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        arc_pdf_shell::set_dock_icon();
        // Native macOS menu bar and App-level action handlers. Registering
        // Undo/Redo globally (quiet-md style) avoids the action being lost
        // when a child view holds focus.
        arc_pdf_shell::set_menus(cx);
        arc_pdf_shell::bind_global_actions(cx);
        // Global PDF actions: key bindings dispatch into PdfWindow's
        // on_action listeners; the window key handler remains a fallback.
        let (save_key, undo_key, redo_key) = if cfg!(target_os = "macos") {
            ("cmd-s", "cmd-z", "cmd-shift-z")
        } else {
            ("ctrl-s", "ctrl-z", "ctrl-shift-z")
        };
        // Go-menu navigation shortcuts, mirroring Arc-macOS Main.storyboard:
        // Previous/Next = ⌥↑/⌥↓, First/Last = Home/End, Back/Forward = ⌘[/⌘].
        // Bound in the "pdf" context so bare text input never triggers them.
        let (back_key, forward_key) = if cfg!(target_os = "macos") {
            ("cmd-[", "cmd-]")
        } else {
            ("ctrl-[", "ctrl-]")
        };
        cx.bind_keys([
            KeyBinding::new(save_key, Save, None),
            KeyBinding::new(undo_key, Undo, Some("pdf")),
            KeyBinding::new(redo_key, Redo, Some("pdf")),
            KeyBinding::new("escape", CancelTool, Some("pdf")),
            KeyBinding::new("alt-up", PreviousPage, Some("pdf")),
            KeyBinding::new("alt-down", NextPage, Some("pdf")),
            KeyBinding::new("home", FirstPage, Some("pdf")),
            KeyBinding::new("end", LastPage, Some("pdf")),
            KeyBinding::new(back_key, GoBack, Some("pdf")),
            KeyBinding::new(forward_key, GoForward, Some("pdf")),
        ]);
        if let Some(path) = initial_pdf.clone() {
            arc_pdf_shell::open_pdf_window_from_menu(path, cx);
        } else if cx.windows().is_empty() {
            open_library(cx);
        }
    });
}

/// Convert `file://` URLs from the platform open-urls callback into PDF paths.
/// Multiple files become multiple tabs in the current PDF window; duplicates
/// and the initial argv path are skipped.
fn open_pdf_urls(urls: Vec<String>, cx: &mut App, skip: Option<&Path>) {
    let mut seen = HashSet::new();
    for url in urls {
        let Ok(parsed) = url::Url::parse(&url) else {
            continue;
        };
        if parsed.scheme() != "file" {
            continue;
        }
        let Ok(path) = parsed.to_file_path() else {
            continue;
        };
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            || !path.is_file()
        {
            continue;
        }
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        if skip == Some(canonical.as_path()) || !seen.insert(canonical.clone()) {
            continue;
        }
        arc_pdf_shell::open_pdf_window_from_menu(canonical, cx);
    }
}

fn open_library(cx: &mut App) {
    arc_pdf_shell::open_library_window(cx);
}
