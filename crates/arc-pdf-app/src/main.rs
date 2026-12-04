use arc_pdf_ui::{
    CancelTool, LibraryWindow, PdfWindow, Save, LIBRARY_DEFAULT_SIZE, LIBRARY_MIN_SIZE,
};
use gpui::*;
use std::path::PathBuf;

fn main() {
    arc_pdf_log::init();
    let app = gpui_platform::application();
    let initial_pdf = std::env::args().nth(1).map(PathBuf::from).filter(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    });

    // Arc-macOS AppDelegate: the Library is the launch window unless the app
    // was opened with a file. quiet-md main.rs: open the workspace window
    // from `app.run` with configured titlebar/min-size options.
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        arc_pdf_ui::set_dock_icon();
        // Global PDF actions: key bindings dispatch into PdfWindow's
        // on_action listeners; the window key handler remains a fallback.
        let save_key = if cfg!(target_os = "macos") {
            "cmd-s"
        } else {
            "ctrl-s"
        };
        cx.bind_keys([
            KeyBinding::new(save_key, Save, None),
            KeyBinding::new("escape", CancelTool, Some("pdf")),
        ]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                open_library(cx);
            }
        })
        .detach();
        if let Some(path) = initial_pdf.clone() {
            arc_pdf_ui::record_recent_document(&path);
            open_pdf_window(path, cx);
        } else {
            open_library(cx);
        }
    });
}

fn open_library(cx: &mut App) {
    let bounds = WindowBounds::centered(None, LIBRARY_DEFAULT_SIZE, cx);
    #[allow(unused_mut)]
    let mut options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(LIBRARY_MIN_SIZE),
        // quiet-md theme::window_background(): Blurred lets the native glass
        // material show through the transparent GPUI surface.
        window_background: if cfg!(target_os = "macos") {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        },
        titlebar: Some(TitlebarOptions {
            // The native title is hidden on macOS; this name is what Windows
            // taskbar and Linux window lists show.
            title: Some("Arc PDF".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(14.))),
        }),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        options.icon = arc_pdf_ui::window_icon();
        options.app_id = Some("arc-pdf".into());
    }
    cx.open_window(options, |window, cx| {
        cx.new(|cx| LibraryWindow::new(window, cx))
    })
    .unwrap();
}

fn open_pdf_window(path: PathBuf, cx: &mut App) {
    #[allow(unused_mut)]
    let mut options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Arc PDF".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        options.icon = arc_pdf_ui::window_icon();
        options.app_id = Some("arc-pdf".into());
    }
    cx.open_window(options, |_window, cx| {
        cx.new(|cx| PdfWindow::new(path.clone(), cx))
    })
    .unwrap();
}
