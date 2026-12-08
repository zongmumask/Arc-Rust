//! Native macOS menu bar, following quiet-md's `cx.set_menus` approach.
//!
//! Menu items dispatch the same GPUI actions as key bindings, so the menu is
//! only an entry point: the actual handlers live on `PdfWindow` / App-level
//! `cx.on_action`. This file only declares the menu tree and the global
//! action handlers.

use crate::pdf_window::{CancelTool, PdfWindow, ReadTool, Redo, Save, TextTool, Undo, WatermarkTool};
use gpui::{App, Menu, MenuItem, OsAction};

gpui::actions!(
    app,
    [
        HideApp,
        QuitApp,
        OpenDocument,
        CloseWindow,
        MinimizeWindow,
        ZoomWindow,
        ToggleFullscreen
    ]
);

/// Install the app menu bar. Call once in `app.run` before opening windows.
pub fn set_menus(cx: &mut App) {
    cx.set_menus(menu_bar());
}

fn menu_bar() -> Vec<Menu> {
    vec![
        Menu {
            name: "Arc PDF".into(),
            items: vec![
                MenuItem::action("Hide Arc PDF", HideApp),
                MenuItem::separator(),
                MenuItem::action("Quit Arc PDF", QuitApp),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("Open…", OpenDocument),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
            ],
            disabled: false,
        },
        Menu {
            name: "Tools".into(),
            items: vec![
                MenuItem::action("Read", ReadTool),
                MenuItem::action("Watermark", WatermarkTool),
                MenuItem::action("Text", TextTool),
                MenuItem::separator(),
                MenuItem::action("Cancel Tool", CancelTool),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![MenuItem::action("Save", Save)],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::action("Full Screen", ToggleFullscreen),
            ],
            disabled: false,
        },
    ]
}

/// Register App-level handlers so actions work regardless of which element
/// has focus — the reason `cmd-z` previously never reached `PdfWindow`.
/// Mirrors quiet-md `app.rs:226-249`.
pub fn bind_global_actions(cx: &mut App) {
    // Undo/Redo are handled by PdfWindow's on_action (now reachable because
    // the root tracks focus). Registering them globally as well would run
    // them twice.
    cx.on_action(|_: &QuitApp, cx| cx.quit());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &CloseWindow, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<PdfWindow>() {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            });
        }
    });
    cx.on_action(|_: &MinimizeWindow, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<PdfWindow>() {
                    let _ = handle.update(cx, |_, window, _| window.minimize_window());
                }
            });
        }
    });
    cx.on_action(|_: &ZoomWindow, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<PdfWindow>() {
                    let _ = handle.update(cx, |_, window, _| window.zoom_window());
                }
            });
        }
    });
    cx.on_action(|_: &ToggleFullscreen, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<PdfWindow>() {
                    let _ = handle.update(cx, |_, window, _| window.toggle_fullscreen());
                }
            });
        }
    });
    // Open… is only an entry point for now: opening the Library does the job.
    cx.on_action(|_: &OpenDocument, cx| {
        crate::open_library_window(cx);
    });
}


