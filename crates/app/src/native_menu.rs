//! macOS native menu bar, mirroring old GPUI `crates/shell/src/menu.rs`.
//!
//! eframe/winit 0.30 does not expose a menu bar API. We install an `NSMenu`
//! directly on `NSApplication.mainMenu` using the same low-level objc2 bridge
//! as `dock_reopen.rs`, and funnel selections into a queue for the egui app.

#[cfg(target_os = "macos")]
mod macos {
    use objc2::ffi;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};
    use std::ffi::CString;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum MenuAction {
        About,
        Preferences,
        HideApp,
        HideOthers,
        ShowAll,
        Quit,
        NewTab,
        CloseTab,
        Open,
        OpenRecent(usize),
        ClearRecent,
        Save,
        SaveAs,
        Print,
        Find,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        Delete,
        SelectAll,
        AddBookmark,
        AddOutlineItem,
        LabelCover,
        LabelArabic,
        LabelRoman,
        SinglePageContinuous,
        TwoPagesContinuous,
        ZoomIn,
        ZoomOut,
        FitWidth,
        FitPage,
        Day,
        Night,
        BatchProcessing,
        Ocr,
        Merge,
        EditMode,
        PagesView,
        Export,
        MarkupHighlight,
        MarkupUnderline,
        MarkupStrikeout,
        MarkupNote,
        PreviousPage,
        NextPage,
        FirstPage,
        LastPage,
        ScrollUp,
        ScrollDown,
        GoBack,
        GoForward,
        Minimize,
        ZoomWindow,
        MainWindow,
        BringAllToFront,
        Help,
    }

    impl MenuAction {
        pub fn label(self) -> &'static str {
            match self {
                Self::Cut => "Cut",
                Self::Paste => "Paste",
                Self::Delete => "Delete",
                Self::SelectAll => "Select All",
                _ => "Action",
            }
        }
    }

    static QUEUE: Mutex<Vec<MenuAction>> = Mutex::new(Vec::new());
    static CONTEXT: Mutex<Option<egui::Context>> = Mutex::new(None);
    static TARGET: AtomicUsize = AtomicUsize::new(0);

    const GROUP_APP: isize = 0;
    const GROUP_FILE: isize = 1;
    const GROUP_EDIT: isize = 2;
    const GROUP_VIEW: isize = 3;
    const GROUP_TOOLS: isize = 4;
    const GROUP_ANNOTATE: isize = 5;
    const GROUP_GO: isize = 6;
    const GROUP_WINDOW: isize = 7;
    const GROUP_HELP: isize = 8;

    fn encode(group: isize, index: usize) -> isize {
        group * 1000 + index as isize
    }

    fn decode(tag: isize) -> Option<MenuAction> {
        let group = tag.div_euclid(1000);
        let index = tag.rem_euclid(1000) as usize;
        let action = match group {
            GROUP_APP => match index {
                0 => MenuAction::About,
                1 => MenuAction::Preferences,
                3 => MenuAction::HideApp,
                4 => MenuAction::HideOthers,
                5 => MenuAction::ShowAll,
                7 => MenuAction::Quit,
                _ => return None,
            },
            GROUP_FILE => match index {
                0 => MenuAction::NewTab,
                1 => MenuAction::CloseTab,
                2 => MenuAction::Open,
                3 => MenuAction::ClearRecent,
                4 => MenuAction::Save,
                5 => MenuAction::SaveAs,
                7 => MenuAction::Print,
                9 => MenuAction::Find,
                _ if (100..200).contains(&index) => MenuAction::OpenRecent(index - 100),
                _ => return None,
            },
            GROUP_EDIT => match index {
                0 => MenuAction::Undo,
                1 => MenuAction::Redo,
                3 => MenuAction::Cut,
                4 => MenuAction::Copy,
                5 => MenuAction::Paste,
                6 => MenuAction::Delete,
                7 => MenuAction::SelectAll,
                9 => MenuAction::AddBookmark,
                10 => MenuAction::AddOutlineItem,
                12 => MenuAction::LabelCover,
                13 => MenuAction::LabelArabic,
                14 => MenuAction::LabelRoman,
                _ => return None,
            },
            GROUP_VIEW => match index {
                0 => MenuAction::SinglePageContinuous,
                1 => MenuAction::TwoPagesContinuous,
                3 => MenuAction::ZoomIn,
                4 => MenuAction::ZoomOut,
                5 => MenuAction::FitWidth,
                6 => MenuAction::FitPage,
                8 => MenuAction::Day,
                9 => MenuAction::Night,
                _ => return None,
            },
            GROUP_TOOLS => match index {
                0 => MenuAction::BatchProcessing,
                1 => MenuAction::Ocr,
                2 => MenuAction::Merge,
                3 => MenuAction::EditMode,
                4 => MenuAction::PagesView,
                5 => MenuAction::Export,
                _ => return None,
            },
            GROUP_ANNOTATE => match index {
                0 => MenuAction::MarkupHighlight,
                1 => MenuAction::MarkupUnderline,
                2 => MenuAction::MarkupStrikeout,
                4 => MenuAction::MarkupNote,
                _ => return None,
            },
            GROUP_GO => match index {
                0 => MenuAction::PreviousPage,
                1 => MenuAction::NextPage,
                2 => MenuAction::FirstPage,
                3 => MenuAction::LastPage,
                4 => MenuAction::ScrollUp,
                5 => MenuAction::ScrollDown,
                7 => MenuAction::GoBack,
                8 => MenuAction::GoForward,
                _ => return None,
            },
            GROUP_WINDOW => match index {
                0 => MenuAction::Minimize,
                1 => MenuAction::ZoomWindow,
                3 => MenuAction::MainWindow,
                4 => MenuAction::BringAllToFront,
                _ => return None,
            },
            GROUP_HELP if index == 0 => MenuAction::Help,
            _ => return None,
        };
        Some(action)
    }

    unsafe extern "C" fn menu_action(_this: *mut AnyObject, _selector: Sel, sender: *mut AnyObject) {
        let tag: isize = msg_send![sender, tag];
        if let Some(action) = decode(tag) {
            if let Ok(mut queue) = QUEUE.lock() {
                queue.push(action);
            }
            if let Ok(guard) = CONTEXT.lock() {
                if let Some(ctx) = guard.as_ref() {
                    ctx.request_repaint();
                }
            }
        }
    }

    fn class(name: &str) -> *mut ffi::objc_class {
        let name = CString::new(name).unwrap();
        unsafe { ffi::objc_getClass(name.as_ptr()) as *mut ffi::objc_class }
    }

    fn target() -> *mut AnyObject {
        let existing = TARGET.load(Ordering::SeqCst);
        if existing != 0 {
            return existing as *mut AnyObject;
        }
        let superclass = class("NSObject");
        let name = CString::new("ArcNativeMenuTarget").unwrap();
        unsafe {
            let existing = ffi::objc_getClass(name.as_ptr()) as *mut ffi::objc_class;
            let cls = if existing.is_null() {
                ffi::objc_allocateClassPair(superclass, name.as_ptr(), 0)
            } else {
                existing
            };
            if !cls.is_null() {
                if existing.is_null() {
                    let imp: Imp = std::mem::transmute(menu_action as *const ());
                    ffi::class_addMethod(cls, sel!(menuAction:).as_ptr(), Some(imp), c"v@:@".as_ptr());
                    ffi::objc_registerClassPair(cls);
                }
                let instance: *mut AnyObject = msg_send![cls as *const AnyClass, new];
                TARGET.store(instance as usize, Ordering::SeqCst);
                instance
            } else {
                std::ptr::null_mut()
            }
        }
    }

    fn ns_string(value: &str) -> *mut AnyObject {
        let text = CString::new(value).unwrap();
        let ns_string = class("NSString");
        unsafe { msg_send![ns_string as *const AnyClass, stringWithUTF8String: text.as_ptr()] }
    }

    fn separator() -> *mut AnyObject {
        let item = class("NSMenuItem");
        unsafe { msg_send![item as *const AnyClass, separatorItem] }
    }

    fn item(title: &str, tag: isize, target: *mut AnyObject) -> *mut AnyObject {
        let allocated: *mut AnyObject = unsafe {
            msg_send![class("NSMenuItem") as *const AnyClass, alloc]
        };
        let selector = sel!(menuAction:);
        let item: *mut AnyObject = unsafe {
            msg_send![
                allocated,
                initWithTitle: ns_string(title)
                action: selector
                keyEquivalent: ns_string("")
            ]
        };
        unsafe {
            let _: () = msg_send![item, setTag: tag];
            let _: () = msg_send![item, setTarget: target];
        }
        item
    }

    fn menu(title: &str) -> *mut AnyObject {
        let allocated: *mut AnyObject = unsafe { msg_send![class("NSMenu") as *const AnyClass, alloc] };
        unsafe { msg_send![allocated, initWithTitle: ns_string(title)] }
    }

    fn add_submenu(parent: *mut AnyObject, title: &str, items: &[*mut AnyObject]) {
        let submenu = menu(title);
        for item in items {
            let _: () = unsafe { msg_send![submenu, addItem: *item] };
        }
        let container = item(title, 0, std::ptr::null_mut());
        unsafe {
            let _: () = msg_send![container, setAction: std::ptr::null::<AnyObject>()];
            let _: () = msg_send![container, setTarget: std::ptr::null::<AnyObject>()];
            let _: () = msg_send![container, setSubmenu: submenu];
            let _: () = msg_send![parent, addItem: container];
        }
    }

    fn add_items(parent: *mut AnyObject, items: &[*mut AnyObject]) {
        for item in items {
            let _: () = unsafe { msg_send![parent, addItem: *item] };
        }
    }

    pub fn install(ctx: &egui::Context) {
        if let Ok(mut guard) = CONTEXT.lock() {
            *guard = Some(ctx.clone());
        }
        let target = target();
        if target.is_null() {
            log::warn!("native menu: failed to create target");
            return;
        }
        let app: *mut AnyObject = unsafe { msg_send![class("NSApplication") as *const AnyClass, sharedApplication] };
        let main = menu("Arc PDF");

        add_submenu(
            main,
            "Arc PDF",
            &[
                item("About Arc PDF", encode(GROUP_APP, 0), target),
                separator(),
                item("Preferences…", encode(GROUP_APP, 1), target),
                separator(),
                item("Hide Arc PDF", encode(GROUP_APP, 3), target),
                item("Hide Others", encode(GROUP_APP, 4), target),
                item("Show All", encode(GROUP_APP, 5), target),
                separator(),
                item("Quit Arc PDF", encode(GROUP_APP, 7), target),
            ],
        );

        let mut file = vec![
            item("New Tab Page", encode(GROUP_FILE, 0), target),
            item("Close Tab Page", encode(GROUP_FILE, 1), target),
            separator(),
            item("Open…", encode(GROUP_FILE, 2), target),
        ];
        let recents = arc_pdf_library::load();
        if !recents.is_empty() {
            let mut recent_items: Vec<*mut AnyObject> = Vec::new();
            for (index, entry) in recents.into_iter().take(10).enumerate() {
                let label = entry
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| entry.path.to_string_lossy().into_owned());
                recent_items.push(item(&label, encode(GROUP_FILE, 100 + index), target));
            }
            recent_items.push(separator());
            recent_items.push(item("Clear Menu", encode(GROUP_FILE, 3), target));
            let container = item("Open Recent", 0, std::ptr::null_mut());
            let submenu = menu("Open Recent");
            add_items(submenu, &recent_items);
            unsafe {
                let _: () = msg_send![container, setAction: std::ptr::null::<AnyObject>()];
                let _: () = msg_send![container, setTarget: std::ptr::null::<AnyObject>()];
                let _: () = msg_send![container, setSubmenu: submenu];
                let _: () = msg_send![main, addItem: container];
            }
        }
        file.extend([
            separator(),
            item("Save…", encode(GROUP_FILE, 4), target),
            item("Save As…", encode(GROUP_FILE, 5), target),
            separator(),
            item("Print", encode(GROUP_FILE, 7), target),
            separator(),
            item("Find…", encode(GROUP_FILE, 9), target),
        ]);
        add_submenu(main, "File", &file);

        add_submenu(
            main,
            "Edit",
            &[
                item("Undo", encode(GROUP_EDIT, 0), target),
                item("Redo", encode(GROUP_EDIT, 1), target),
                separator(),
                item("Cut", encode(GROUP_EDIT, 3), target),
                item("Copy", encode(GROUP_EDIT, 4), target),
                item("Paste", encode(GROUP_EDIT, 5), target),
                item("Delete", encode(GROUP_EDIT, 6), target),
                item("Select All", encode(GROUP_EDIT, 7), target),
                separator(),
                item("Add Bookmark", encode(GROUP_EDIT, 9), target),
                item("Add Outline Item", encode(GROUP_EDIT, 10), target),
                separator(),
                item("Label as Cover", encode(GROUP_EDIT, 12), target),
                item("Label This Page Forward as 1, 2, 3…", encode(GROUP_EDIT, 13), target),
                item("Label This Page Forward as i, ii, iii…", encode(GROUP_EDIT, 14), target),
            ],
        );

        add_submenu(
            main,
            "View",
            &[
                item("Single Page Continuous", encode(GROUP_VIEW, 0), target),
                item("Two Pages Continuous", encode(GROUP_VIEW, 1), target),
                separator(),
                item("Zoom in", encode(GROUP_VIEW, 3), target),
                item("Zoom out", encode(GROUP_VIEW, 4), target),
                item("Fit Width", encode(GROUP_VIEW, 5), target),
                item("Fit Page", encode(GROUP_VIEW, 6), target),
                separator(),
                item("Day", encode(GROUP_VIEW, 8), target),
                item("Night", encode(GROUP_VIEW, 9), target),
            ],
        );

        add_submenu(
            main,
            "Tools",
            &[
                item("Batch Processing…", encode(GROUP_TOOLS, 0), target),
                item("OCR…", encode(GROUP_TOOLS, 1), target),
                item("Merge…", encode(GROUP_TOOLS, 2), target),
                item("Edit Mode", encode(GROUP_TOOLS, 3), target),
                item("Pages", encode(GROUP_TOOLS, 4), target),
                item("Export…", encode(GROUP_TOOLS, 5), target),
            ],
        );

        add_submenu(
            main,
            "Annotate",
            &[
                item("Highlight", encode(GROUP_ANNOTATE, 0), target),
                item("Underline", encode(GROUP_ANNOTATE, 1), target),
                item("Strikeout", encode(GROUP_ANNOTATE, 2), target),
                separator(),
                item("Note", encode(GROUP_ANNOTATE, 4), target),
            ],
        );

        add_submenu(
            main,
            "Go",
            &[
                item("Previous Page", encode(GROUP_GO, 0), target),
                item("Next Page", encode(GROUP_GO, 1), target),
                item("First Page", encode(GROUP_GO, 2), target),
                item("Last Page", encode(GROUP_GO, 3), target),
                item("Up", encode(GROUP_GO, 4), target),
                item("Down", encode(GROUP_GO, 5), target),
                separator(),
                item("Go Back", encode(GROUP_GO, 7), target),
                item("Go Forward", encode(GROUP_GO, 8), target),
            ],
        );

        add_submenu(
            main,
            "Window",
            &[
                item("Minimize", encode(GROUP_WINDOW, 0), target),
                item("Zoom", encode(GROUP_WINDOW, 1), target),
                separator(),
                item("Main Window", encode(GROUP_WINDOW, 3), target),
                item("Bring All to Front", encode(GROUP_WINDOW, 4), target),
            ],
        );

        add_submenu(
            main,
            "Help",
            &[item("Arc PDF Help", encode(GROUP_HELP, 0), target)],
        );

        unsafe {
            let _: () = msg_send![app, setMainMenu: main];
        }
    }

    pub fn take_actions() -> Vec<MenuAction> {
        QUEUE
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum MenuAction {
        Noop,
    }

    impl MenuAction {
        pub fn label(self) -> &'static str {
            "Action"
        }
    }

    pub fn install(_ctx: &egui::Context) {}
    pub fn take_actions() -> Vec<MenuAction> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
pub use macos::{install, take_actions, MenuAction};
#[cfg(not(target_os = "macos"))]
pub use other::{install, take_actions, MenuAction};
