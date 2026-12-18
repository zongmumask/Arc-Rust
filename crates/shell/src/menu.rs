//! Native macOS menu bar, aligned to Arc-macOS `Main.storyboard`.
//!
//! Menu structure mirrors the Swift app 1:1. Menu items dispatch GPUI actions
//! (or `OsAction` for the standard Edit items), so the menu is only an entry
//! point; handlers live on `PdfWindow` / App-level `cx.on_action`.

use crate::pdf_window::{
    EditMode, MarkupHighlight, MarkupNote, MarkupStrikeout, MarkupUnderline, PagesView, Redo, Save,
    Undo,
};
use crate::settings_window::SettingsWindow;
use crate::tabbed_pdf_window::TabbedPdfWindow;
use gpui::{App, Menu, MenuItem, OsAction};
use std::path::PathBuf;

/// Action carrying a path for `File ▸ Open Recent` entries.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(no_json)]
pub struct OpenRecentPath(pub PathBuf);

// Menu-only actions. Those without a backend yet are registered as no-ops
// (entry points first, per the migration plan).
gpui::actions!(
    app,
    [
        About,
        Preferences,
        HideApp,
        HideOthers,
        ShowAll,
        QuitApp,
        NewTab,
        CloseTab,
        OpenDocument,
        OpenRecent,
        ClearRecent,
        SaveAs,
        Print,
        Find,
        Cut,
        Copy,
        Paste,
        Delete,
        SelectAll,
        AddBookmark,
        AddOutlineItem,
        PageLabels,
        LabelCover,
        LabelArabic,
        LabelRoman,
        SinglePageContinuous,
        TwoPagesContinuous,
        ZoomIn,
        ZoomOut,
        FitWidth,
        FitPage,
        Theme,
        Day,
        Night,
        BatchProcessing,
        OCR,
        Merge,
        Export,
        PreviousPage,
        NextPage,
        FirstPage,
        LastPage,
        ScrollUp,
        ScrollDown,
        GoBack,
        GoForward,
        MinimizeWindow,
        ZoomWindow,
        MainWindow,
        BringAllToFront,
        Help
    ]
);

/// Install the app menu bar. Call once in `app.run` before opening windows.
pub fn set_menus(cx: &mut App) {
    cx.set_menus(menu_bar());
}

fn menu(name: &str, items: Vec<MenuItem>) -> Menu {
    Menu {
        name: name.into(),
        items,
        disabled: false,
    }
}

fn menu_bar() -> Vec<Menu> {
    vec![
        menu(
            crate::APP_NAME,
            vec![
                MenuItem::action("About Arc PDF", About),
                MenuItem::separator(),
                MenuItem::action("Preferences…", Preferences),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", gpui::SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Arc PDF", HideApp),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Arc PDF", QuitApp),
            ],
        ),
        menu(
            "File",
            vec![
                MenuItem::action("New Tab Page", NewTab),
                MenuItem::action("Close Tab Page", CloseTab),
                MenuItem::separator(),
                MenuItem::action("Open…", OpenDocument),
                MenuItem::submenu(menu("Open Recent", {
                    let mut items: Vec<MenuItem> = arc_pdf_library::load()
                        .into_iter()
                        .take(10)
                        .filter(|entry| entry.path.exists())
                        .map(|entry| {
                            let label = entry
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| entry.path.to_string_lossy().into_owned());
                            MenuItem::action(label, OpenRecentPath(entry.path))
                        })
                        .collect();
                    if !items.is_empty() {
                        items.push(MenuItem::separator());
                    }
                    items.push(MenuItem::action("Clear Menu", ClearRecent));
                    items
                })),
                MenuItem::separator(),
                MenuItem::action("Save…", Save),
                MenuItem::action("Save As…", SaveAs),
                MenuItem::separator(),
                MenuItem::action("Print", Print),
                MenuItem::separator(),
                MenuItem::action("Find…", Find),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Delete", Delete, OsAction::Cut),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Add Bookmark", AddBookmark),
                MenuItem::action("Add Outline Item", AddOutlineItem),
                MenuItem::separator(),
                MenuItem::submenu(menu(
                    "Page Labels",
                    vec![
                        MenuItem::action("Label as Cover", LabelCover),
                        MenuItem::action("Label This Page Forward as 1, 2, 3…", LabelArabic),
                        MenuItem::action("Label This Page Forward as i, ii, iii…", LabelRoman),
                    ],
                )),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Single Page Continuous", SinglePageContinuous),
                MenuItem::action("Two Pages Continuous", TwoPagesContinuous),
                MenuItem::separator(),
                MenuItem::action("Zoom in", ZoomIn),
                MenuItem::action("Zoom out", ZoomOut),
                MenuItem::action("Fit Width", FitWidth),
                MenuItem::action("Fit Page", FitPage),
                MenuItem::separator(),
                MenuItem::submenu(menu(
                    "Theme",
                    vec![
                        MenuItem::action("Day", Day),
                        MenuItem::action("Night", Night),
                    ],
                )),
                MenuItem::separator(),
            ],
        ),
        menu(
            "Tools",
            vec![
                MenuItem::action("Batch Processing…", BatchProcessing),
                MenuItem::action("OCR…", OCR),
                MenuItem::action("Merge…", Merge),
                MenuItem::action("Edit Mode", EditMode),
                MenuItem::action("Pages", PagesView),
                MenuItem::action("Export…", Export),
            ],
        ),
        menu(
            "Annotate",
            vec![
                MenuItem::action("Highlight", MarkupHighlight),
                MenuItem::action("Underline", MarkupUnderline),
                MenuItem::action("Strikeout", MarkupStrikeout),
                MenuItem::separator(),
                MenuItem::action("Note", MarkupNote),
            ],
        ),
        menu(
            "Go",
            vec![
                MenuItem::action("Previous Page", PreviousPage),
                MenuItem::action("Next Page", NextPage),
                MenuItem::action("First Page", FirstPage),
                MenuItem::action("Last Page", LastPage),
                MenuItem::action("Up", ScrollUp),
                MenuItem::action("Down", ScrollDown),
                MenuItem::separator(),
                MenuItem::action("Go Back", GoBack),
                MenuItem::action("Go Forward", GoForward),
            ],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::separator(),
                MenuItem::action("Main Window", MainWindow),
                MenuItem::action("Bring All to Front", BringAllToFront),
            ],
        ),
        menu("Help", vec![MenuItem::action("Arc PDF Help", Help)]),
    ]
}

/// Register App-level handlers for actions that do not need a focused window.
/// Window-scoped actions (Undo/Redo/Save/tools/navigation) are handled by
/// `PdfWindow`'s `on_action`/`capture_action` listeners.
pub fn bind_global_actions(cx: &mut App) {
    cx.on_action(|_: &QuitApp, cx| cx.quit());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &OpenDocument, cx| crate::open_library_window(cx));
    cx.on_action(|_: &CloseTab, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<TabbedPdfWindow>() {
                    let _ = handle.update(cx, |this, window, cx| this.close_active_tab(window, cx));
                }
            });
        }
    });
    cx.on_action(|_: &MinimizeWindow, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<TabbedPdfWindow>() {
                    let _ = handle.update(cx, |_, window, _| window.minimize_window());
                }
            });
        }
    });
    cx.on_action(|_: &ZoomWindow, cx| {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                if let Some(handle) = window.downcast::<TabbedPdfWindow>() {
                    let _ = handle.update(cx, |_, window, _| window.zoom_window());
                }
            });
        }
    });
    cx.on_action(|_: &BringAllToFront, cx| cx.defer(|cx| cx.activate(false)));

    // Entry points without a backend yet: no-op handlers keep GPUI from
    // logging "unhandled action" and let the menu items stay clickable.
    cx.on_action(|_: &About, cx| crate::about::AboutWindow::open(cx));
    cx.on_action(|_: &Preferences, cx| SettingsWindow::open(cx));
    cx.on_action(|_: &OpenRecent, cx| crate::open_library_window(cx));
    cx.on_action(|_: &ClearRecent, _| arc_pdf_library::clear());
    cx.on_action(|action: &OpenRecentPath, cx| {
        crate::open_pdf_window_from_menu(action.0.clone(), cx);
    });
    cx.on_action(|_: &SaveAs, _| {});
    cx.on_action(|_: &Print, _| {});
    cx.on_action(|_: &Find, _| {});
    cx.on_action(|_: &AddBookmark, _| {});
    cx.on_action(|_: &AddOutlineItem, _| {});
    cx.on_action(|_: &PageLabels, _| {});
    cx.on_action(|_: &LabelCover, _| {});
    cx.on_action(|_: &LabelArabic, _| {});
    cx.on_action(|_: &LabelRoman, _| {});
    cx.on_action(|_: &SinglePageContinuous, _| {});
    cx.on_action(|_: &TwoPagesContinuous, _| {});
    cx.on_action(|_: &ZoomIn, _| {});
    cx.on_action(|_: &ZoomOut, _| {});
    cx.on_action(|_: &FitWidth, _| {});
    cx.on_action(|_: &FitPage, _| {});
    cx.on_action(|_: &Theme, _| {});
    cx.on_action(|_: &Day, _| {});
    cx.on_action(|_: &Night, _| {});
    cx.on_action(|_: &BatchProcessing, _| {});
    cx.on_action(|_: &OCR, _| {});
    cx.on_action(|_: &Merge, _| {});
    cx.on_action(|_: &Export, _| {});
    cx.on_action(|_: &PreviousPage, _| {});
    cx.on_action(|_: &NextPage, _| {});
    cx.on_action(|_: &FirstPage, _| {});
    cx.on_action(|_: &LastPage, _| {});
    cx.on_action(|_: &ScrollUp, _| {});
    cx.on_action(|_: &ScrollDown, _| {});
    cx.on_action(|_: &GoBack, _| {});
    cx.on_action(|_: &GoForward, _| {});
    cx.on_action(|_: &MainWindow, _| {});
    cx.on_action(|_: &Help, _| {});
}
