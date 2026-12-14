//! GPUI port of Arc-macOS `LibraryWindowController`.
//!
//! Startup rule is the same as `AppDelegate.applicationDidFinishLaunching`:
//! the library is shown unless the app was launched with a PDF file.

use gpui::prelude::*;
use gpui::*;
use gpui::{InteractiveElement, StatefulInteractiveElement};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::i18n::tr;
use crate::pdf_window::PdfWindow;
use crate::tooltip::TipExt;
use crate::recents::RecentEntry;
use crate::thumbnails::{self, ThumbnailKey, ThumbnailKind};
use crate::window_state;
const LIBRARY_GRID_COLUMNS: usize = 4;

fn with_tooltip(
    button: Stateful<Div>,
    label: &'static str,
    shortcut: Option<&str>,
) -> Stateful<Div> {
    button.tip(label, shortcut)
}

use crate::style::{
    small_shadow, toolbar_icon_button, BROWSER_MIN, CARD_GAP, CARD_HEIGHT, CARD_WIDTH,
    CONTENT_MARGIN, DELETED_FILE_SVG, LIBRARY_FOLDER_SVG, LIBRARY_RECENT_SVG, LIBRARY_SEARCH_SVG, LIBRARY_SIDEBAR_SVG,
    LIBRARY_SORT_SVG, LIBRARY_STARRED_SVG, LIST_BULLET_SVG, MODE_PAGES_SVG,
    SIDEBAR_MAX, SIDEBAR_MIN, SIDEBAR_WIDTH, STAR_FILL_SVG, STAR_SVG, TitleBarExt, TOOLBAR_HEIGHT,
    TOOLBAR_ICON_SIZE, TOOLS_BATCH_SVG,
};

/// Window options for documents: draw the toolbar in the macOS titlebar row,
/// clear of the traffic lights, just like the library window.
pub fn pdf_window_options(cx: &App) -> WindowOptions {
    let bounds = window_state::pdf_bounds(px(800.), px(600.))
        .map(WindowBounds::Windowed)
        .unwrap_or_else(|| WindowBounds::centered(None, size(px(1200.), px(800.)), cx));
    #[allow(unused_mut)]
    let mut options = WindowOptions {
        window_bounds: Some(bounds),
        // Same material as the Library and batch windows: in Light mode a
        // default Opaque background paints the transparent titlebar row black.
        window_background: if cfg!(target_os = "macos") {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        },
        titlebar: Some(TitlebarOptions {
            // The native title is hidden on macOS; this name is what Windows
            // taskbar and Linux window lists show.
            title: Some(crate::APP_NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(14.))),
        }),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        options.icon = crate::platform::window_icon();
        options.app_id = Some("arc-pdf".into());
    }
    options
}

/// Open the library in its own window. Callers that replace the last PDF
/// window open this first so a window remains while the old one tears down.
pub fn open_library_window(cx: &mut App) {
    let bounds = window_state::library_bounds(
        crate::LIBRARY_MIN_SIZE.width,
        crate::LIBRARY_MIN_SIZE.height,
    )
    .map(WindowBounds::Windowed)
    .unwrap_or_else(|| WindowBounds::centered(None, crate::LIBRARY_DEFAULT_SIZE, cx));
    #[allow(unused_mut)]
    let mut options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(crate::LIBRARY_MIN_SIZE),
        window_background: if cfg!(target_os = "macos") {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        },
        titlebar: Some(TitlebarOptions {
            title: Some(crate::APP_NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(14.))),
        }),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        options.icon = crate::platform::window_icon();
        options.app_id = Some("arc-pdf".into());
    }
    cx.open_window(options, |window, cx| {
        cx.new(|cx| LibraryWindow::new(window, cx))
    })
    .unwrap();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibrarySource {
    Recent,
    Starred,
}

impl LibrarySource {
    fn title(self) -> String {
        match self {
            Self::Recent => tr("Recents").into_owned(),
            Self::Starred => tr("Starred").into_owned(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewStyle {
    Gallery,
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortOption {
    Name,
    CreatedDate,
    ModifiedDate,
    Size,
    Kind,
}

impl SortOption {
    const ALL: [Self; 5] = [
        Self::Name,
        Self::CreatedDate,
        Self::ModifiedDate,
        Self::Size,
        Self::Kind,
    ];

    fn title(self) -> String {
        match self {
            Self::Name => tr("Name").into_owned(),
            Self::CreatedDate => tr("Created Date").into_owned(),
            Self::ModifiedDate => tr("Modified Date").into_owned(),
            Self::Size => tr("Size").into_owned(),
            Self::Kind => tr("Kind").into_owned(),
        }
    }
}

pub struct LibraryWindow {
    appearance: WindowAppearance,
    focus: FocusHandle,
    source: LibrarySource,
    style: ViewStyle,
    sort: SortOption,
    sort_menu_open: bool,
    search: String,
    sidebar_open: bool,
    sidebar_width: Pixels,
    entries: Vec<RecentEntry>,
    thumbnails: HashMap<ThumbnailKey, Arc<Image>>,
    thumbnail_pending: RefCell<HashSet<ThumbnailKey>>,
    sidebar_drag: bool,
    #[cfg(target_os = "macos")]
    glass: crate::platform::NativeSidebarGlass,
}

impl LibraryWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let appearance = window.appearance();
        window.observe_window_appearance(|_window, _cx| {}).detach();
        cx.observe_window_bounds(window, |_, window, _| {
            window_state::remember_library(window);
        })
        .detach();

        Self {
            appearance,
            focus: cx.focus_handle(),
            source: LibrarySource::Recent,
            style: ViewStyle::Gallery,
            sort: SortOption::ModifiedDate,
            sort_menu_open: false,
            search: String::new(),
            sidebar_open: true,
            sidebar_width: SIDEBAR_WIDTH,
            entries: crate::recents::load(),
            thumbnails: HashMap::new(),
            thumbnail_pending: RefCell::new(HashSet::new()),
            sidebar_drag: false,
            #[cfg(target_os = "macos")]
            glass: crate::platform::NativeSidebarGlass::default(),
        }
    }

    /// Add a document to the library, matching RecentDocumentsStore's
    /// "most recent first, deduplicated" semantics.
    pub fn add_document(&mut self, path: PathBuf) {
        crate::recents::record(&path);
        self.entries = crate::recents::load();
    }

    fn select_source(&mut self, source: LibrarySource, cx: &mut Context<Self>) {
        self.source = source;
        self.sort_menu_open = false;
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.sort_menu_open = false;
        cx.notify();
    }

    fn toggle_style(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.style = match self.style {
            ViewStyle::Gallery => ViewStyle::List,
            ViewStyle::List => ViewStyle::Gallery,
        };
        self.sort_menu_open = false;
        cx.notify();
    }

    fn toggle_sort_menu(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.sort_menu_open = !self.sort_menu_open;
        cx.notify();
    }

    fn open_pdf(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sort_menu_open = false;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose a File").into_owned().into()),
            extensions: Some(vec!["pdf".into()]),
        });
        let current_window = window.window_handle();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    crate::recents::record(&path);
                    // Open first so the app keeps a window while the Library
                    // window is being closed.
                    cx.update(|app| {
                        let options = pdf_window_options(app);
                        app.open_window(options, |window, cx| {
                            let view = cx.new(|cx| PdfWindow::new(path.clone(), cx));
                            view.update(cx, |view, cx| view.observe_window_bounds(window, cx));
                            view
                        })
                        .ok();
                    });
                    cx.update(|app| {
                        let _ = current_window.update(app, |_, window, _| {
                            crate::platform::native_close(window);
                        });
                    });
                }
            }
            Ok::<(), gpui::private::anyhow::Error>(())
        })
        .detach();
    }

    fn open_document(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.sort_menu_open = false;
        self.add_document(path.clone());
        let current_window = window.window_handle();
        cx.spawn(async move |_, cx| {
            // Match the Open button: create the PDF window before closing the
            // Library, and do both outside the click event's synchronous
            // dispatch. Closing an NSWindow from inside a mouse listener can
            // re-enter AppKit teardown and crash the app.
            let opened = cx.update(|app| {
                let options = pdf_window_options(app);
                app.open_window(options, |window, cx| {
                    let view = cx.new(|cx| PdfWindow::new(path.clone(), cx));
                    view.update(cx, |view, cx| view.observe_window_bounds(window, cx));
                    view
                })
                .is_ok()
            });
            if !opened {
                return Ok::<(), gpui::private::anyhow::Error>(());
            }
            cx.update(|app| {
                let _ = current_window.update(app, |_, window, _| {
                    crate::platform::native_close(window);
                });
            });
            Ok::<(), gpui::private::anyhow::Error>(())
        })
        .detach();
    }

    fn is_dark(&self) -> bool {
        matches!(
            self.appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        )
    }

    fn visible_entries(&self) -> Vec<RecentEntry> {
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                let wanted = match self.source {
                    LibrarySource::Recent => true,
                    LibrarySource::Starred => entry.starred,
                };
                let matches = self.search.is_empty()
                    || entry
                        .path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.to_lowercase().contains(&self.search.to_lowercase())
                        });
                wanted && matches
            })
            .cloned()
            .collect();

        match self.sort {
            SortOption::Name | SortOption::Kind => {
                entries.sort_by(|a, b| a.path.file_name().cmp(&b.path.file_name()))
            }
            SortOption::CreatedDate | SortOption::ModifiedDate => {
                entries.sort_by_key(|a| std::cmp::Reverse(a.last_opened))
            }
            SortOption::Size => entries.sort_by(|a, b| {
                std::fs::metadata(&b.path)
                    .map(|m| m.len())
                    .unwrap_or(0)
                    .cmp(&std::fs::metadata(&a.path).map(|m| m.len()).unwrap_or(0))
            }),
        }
        entries
    }

    fn icon_tinted(icon: &'static [u8], color: impl Into<Hsla>, size: Pixels) -> Svg {
        svg().data(icon).size(size).text_color(color.into())
    }

    /// Cached thumbnail for a document, requesting generation on a miss.
    fn thumbnail(
        &self,
        path: &Path,
        kind: ThumbnailKind,
        cx: &mut Context<Self>,
    ) -> Option<Arc<Image>> {
        let key = thumbnails::key_for(path, kind)?;
        if let Some(image) = self.thumbnails.get(&key) {
            return Some(image.clone());
        }
        if !self.thumbnail_pending.borrow_mut().insert(key.clone()) {
            return None;
        }
        let render_path = path.to_path_buf();
        let task = cx
            .background_executor()
            .spawn(async move { thumbnails::generate(&render_path, kind) });
        cx.spawn(async move |this, cx| {
            let image = task.await;
            this.update(cx, |this, cx| {
                this.thumbnail_pending.borrow_mut().remove(&key);
                if let Some(image) = image {
                    if this.thumbnails.len() > 200 {
                        this.thumbnails.clear();
                    }
                    this.thumbnails.insert(key, image);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        None
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.is_dark();
        #[cfg(target_os = "macos")]
        let sidebar_bg = if crate::platform::NativeSidebarGlass::supported() {
            hsla(0.0, 0.0, 0.0, 0.0)
        } else {
            hsla(0.0, 0.0, 0.0, if dark { 0.22 } else { 0.12 })
        };
        #[cfg(not(target_os = "macos"))]
        let sidebar_bg = if dark { rgb(0x232325) } else { rgb(0xECECEE) };
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let muted: Hsla = if dark { rgb(0x98989D).into() } else { rgb(0x6E6E73).into() };
        let accent: Hsla = if dark { rgb(0x0A84FF).into() } else { rgb(0x007AFF).into() };
        let selected_bg = if dark {
            hsla(0.60, 0.95, 0.55, 0.15)
        } else {
            hsla(0.60, 0.95, 0.50, 0.15)
        };
        let starred_count = self.entries.iter().filter(|entry| entry.starred).count();

        let mut rows = Vec::new();
        for (source, label, count, id, icon) in [
            (
                LibrarySource::Recent,
                "Recents",
                self.entries.len(),
                "library-source-recent",
                LIBRARY_RECENT_SVG,
            ),
            (
                LibrarySource::Starred,
                "Starred",
                starred_count,
                "library-source-starred",
                LIBRARY_STARRED_SVG,
            ),
        ] {
            let selected = self.source == source;
            let icon_color = if selected { accent } else { muted };
            let text_color = if selected { accent } else { fg.into() };
            let count_color = if selected { accent } else { muted };
            rows.push(
                div()
                    .id(id)
                    .h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(text_color)
                    .when(selected, |d| d.bg(selected_bg).font_weight(FontWeight::SEMIBOLD))
                    .when(!selected, |d| d.hover(|s| s.bg(hsla(0., 0., 0., 0.06))))
                    .child(Self::icon_tinted(icon, icon_color, px(16.)))
                    .child(div().flex_1().child(tr(label).into_owned()))
                    .when(count > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(count_color)
                                .child(count.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.select_source(source, cx)))
                    .into_any_element(),
            );
        }

        div()
            .w(self.sidebar_width)
            .min_w(SIDEBAR_MIN)
            .max_w(SIDEBAR_MAX)
            .h_full()
            .flex_none()
            .bg(sidebar_bg)
            .text_color(fg)
            // quiet-md keeps the collapse button in the sidebar header, clear
            // of the traffic lights, so the pane's title can sit by the split.
            .child(
                div()
                    .h(TOOLBAR_HEIGHT)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pl(px(92.))
                    .pr(px(10.))
                    .title_bar()
                    .child(div().flex_1())
                    .child(with_tooltip(
                        toolbar_icon_button("library-sidebar-collapse", LIBRARY_SIDEBAR_SVG, dark, Hsla::from(fg))
                            .no_drag()
                            .text_color(Hsla::from(fg))
                            .on_click(cx.listener(Self::toggle_sidebar)),
                        "Toggle Sidebar",
                        Some("⌘ + ⌥ + B"),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pt(px(4.))
                    .px(px(10.))
                    .children(rows),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.is_dark();
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let muted: Hsla = if dark { rgb(0x98989D).into() } else { rgb(0x6E6E73).into() };
        let border = if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) };
        let icon_color: Hsla = fg.into();
        let view_style_icon = if self.style == ViewStyle::Gallery {
            MODE_PAGES_SVG
        } else {
            LIST_BULLET_SVG
        };

        // Like quiet-md's top bar: no fill of its own and no hairline below.
        // The header shares the browser pane's surface, so the area left of the
        // title cannot show a separate colour block over the native glass.
        div()
            .h(TOOLBAR_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .text_color(fg)
            // quiet-md's whole header row: drag anywhere, double-click zooms.
            .title_bar()
            .when(!self.sidebar_open, |d| {
                d.child(with_tooltip(
                    toolbar_icon_button("library-sidebar-toggle", LIBRARY_SIDEBAR_SVG, dark, icon_color)
                        .no_drag()
                        .text_color(icon_color)
                        .on_click(cx.listener(Self::toggle_sidebar)),
                    "Toggle Sidebar",
                    Some("⌘ + ⌥ + B"),
                ))
            })
            .child(
                div()
                    .when(!self.sidebar_open, |d| d.pl(px(8.)))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.source.title()),
            )
            .child(div().flex_1())
            .child(with_tooltip(
                toolbar_icon_button("library-open-file", LIBRARY_FOLDER_SVG, dark, icon_color)
                    .no_drag()
                    .text_color(icon_color)
                    .on_click(cx.listener(Self::open_pdf)),
                "Open File",
                Some("⌘ + O"),
            ))
            .child(
                div()
                    .relative()
                    .child(with_tooltip(
                        toolbar_icon_button("library-sort", LIBRARY_SORT_SVG, dark, icon_color)
                            .no_drag()
                            .text_color(icon_color)
                            .on_click(cx.listener(Self::toggle_sort_menu)),
                        "Sort",
                        None,
                    ))
                    .when(self.sort_menu_open, |d| {
                        d.child(deferred(
                            div()
                                .id("library-sort-dismiss")
                                .absolute()
                                .top(px(0.))
                                .left(px(0.))
                                .size(px(0.))
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    if this.sort_menu_open {
                                        this.sort_menu_open = false;
                                        cx.notify();
                                    }
                                })),
                        ))
                        .child(
                            div()
                                .absolute()
                                .top(px(32.))
                                .right(px(0.))
                                .w(px(180.))
                                .flex()
                                .flex_col()
                                .p(px(4.))
                                .rounded(px(6.))
                                .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
                                .border_1()
                                .border_color(border)
                                .shadow(small_shadow())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .children(SortOption::ALL.into_iter().map(|option| {
                                    let selected = self.sort == option;
                                    div()
                                        .id(ElementId::Name(
                                            format!("library-sort-{:?}", option).into(),
                                        ))
                                        .h(px(26.))
                                        .flex()
                                        .items_center()
                                        .px(px(8.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .text_size(px(13.))
                                        .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                                        .child(if selected { "✓ " } else { "   " }.to_string())
                                        .child(option.title())
                                        .hover(|d| d.bg(hsla(0., 0., 0., 0.06)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.sort = option;
                                            this.sort_menu_open = false;
                                            cx.notify();
                                        }))
                                        .into_any_element()
                                })),
                        )
                    }),
            )
            .child(with_tooltip(
                toolbar_icon_button("library-view-style", view_style_icon, dark, icon_color)
                    .no_drag()
                    .text_color(icon_color)
                    .on_click(cx.listener(Self::toggle_style)),
                "Switch View",
                None,
            ))
            .child(
                div()
                    .id("library-search")
                    .no_drag()
                    .w(px(180.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(Self::icon_tinted(LIBRARY_SEARCH_SVG, muted, TOOLBAR_ICON_SIZE))
                    .child(if self.search.is_empty() {
                        tr("Search Documents").into_owned()
                    } else {
                        self.search.clone()
                    }),
            )
    }

    fn render_card(
        &self,
        entry: &RecentEntry,
        item_w: Pixels,
        item_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dark = self.is_dark();
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let muted: Hsla = if dark { rgb(0x98989D).into() } else { rgb(0x6E6E73).into() };
        let accent: Hsla = if dark { rgb(0x0A84FF).into() } else { rgb(0x007AFF).into() };
        // macOS `DocumentCollectionItem` puts a soft 5pt shadow on the
        // rounded card instead of a hairline border; use the same shadow here.
        let cover_w = px((f32::from(item_w) - 32.0).max(32.0));
        let cover_h = px((f32::from(item_h) - 68.0).max(32.0));
        let placeholder_size = px((f32::from(cover_w) * 0.5).max(24.0));
        let name = entry
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Untitled")
            .to_string();
        let open_path = entry.path.clone();
        let star_path = entry.path.clone();
        let metadata = std::fs::metadata(&entry.path).ok();
        let missing = metadata.is_none();
        let thumbnail = self.thumbnail(&entry.path, ThumbnailKind::Gallery, cx);
        let cover: AnyElement = if let Some(image) = thumbnail {
            img(image)
                .w(cover_w)
                .h(cover_h)
                .object_fit(ObjectFit::Contain)
                .rounded(px(5.))
                .shadow(small_shadow())
                .into_any_element()
        } else if missing {
            div()
                .w(cover_w)
                .h(cover_h)
                .rounded(px(5.))
                .bg(rgb(0xFFFFFF))
                .shadow(small_shadow())
                .flex()
                .items_center()
                .justify_center()
                .child(Self::icon_tinted(DELETED_FILE_SVG, muted, placeholder_size))
                .into_any_element()
        } else {
            // Thumbnail is still being generated: reserve the same shadowed
            // slot so the cover outline does not pop in when it arrives.
            div()
                .w(cover_w)
                .h(cover_h)
                .rounded(px(5.))
                .bg(rgb(0xFFFFFF))
                .shadow(small_shadow())
                .into_any_element()
        };
        let size = metadata
            .map(|m| {
                let bytes = m.len();
                if bytes >= 1024 * 1024 {
                    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
                } else {
                    format!("{} KB", bytes / 1024)
                }
            })
            .unwrap_or_else(|| tr("Unknow size").into_owned());

        div()
            .id(ElementId::Name(format!("library-card-{}", open_path.display()).into()))
            .w(item_w)
            .h(item_h)
            .flex_none()
            .rounded(px(5.))
            .cursor_pointer()
            .child(
                div()
                    .h(cover_h)
                    .mx(px(16.))
                    .mt(px(10.))
                    .child(cover),
            )
            .child(
                div()
                    .mt(px(8.))
                    .mx(px(16.))
                    .text_size(px(14.))
                    .text_color(fg)
                    .truncate()
                    .child(name),
            )
            .child(
                div()
                    .mt(px(2.))
                    .mx(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(11.))
                    .text_color(muted)
                    .child("1/1")
                    .child(div().w(px(1.)).h(px(12.)).bg(accent).opacity(0.5))
                    .child(size)
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(ElementId::Name(format!("star-{}", star_path.display()).into()))
                            .w(px(24.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(Self::icon_tinted(
                                if entry.starred { STAR_FILL_SVG } else { STAR_SVG },
                                if entry.starred { accent } else { muted },
                                px(14.),
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = star_path.clone();
                                if let Some(entry) =
                                    this.entries.iter_mut().find(|e| e.path == path)
                                {
                                    entry.starred = !entry.starred;
                                    crate::recents::set_starred(&path, entry.starred);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_document(open_path.clone(), window, cx);
            }))
    }

    fn render_browser(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.is_dark();
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let muted: Hsla = if dark { rgb(0x98989D).into() } else { rgb(0x6E6E73).into() };
        let accent: Hsla = if dark { rgb(0x0A84FF).into() } else { rgb(0x007AFF).into() };
        let entries = self.visible_entries();

        let content = if entries.is_empty() {
            let message = if !self.search.is_empty() {
                format!("No results for \"{}\"", self.search)
            } else if self.source == LibrarySource::Starred {
                tr("No starred files").into_owned()
            } else {
                tr("No Recents").into_owned()
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(div().text_size(px(20.)).text_color(fg).child(message))
                .into_any_element()
        } else if self.style == ViewStyle::Gallery {
            let sidebar = if self.sidebar_open {
                f32::from(self.sidebar_width)
            } else {
                0.0
            };
            let browser_width =
                (f32::from(window.viewport_size().width) - sidebar).max(f32::from(BROWSER_MIN));
            let margins = 2.0 * f32::from(CONTENT_MARGIN);
            let gaps = (LIBRARY_GRID_COLUMNS as f32 - 1.0) * f32::from(CARD_GAP);
            let item_width = px(
                ((browser_width - margins - gaps) / LIBRARY_GRID_COLUMNS as f32).max(72.0),
            );
            // Give the card extra vertical room so the gap between the cover
            // and the filename stays visible without clipping the metadata row.
            let item_height = px(
                f32::from(item_width)
                    * (f32::from(CARD_HEIGHT) / f32::from(CARD_WIDTH) + 0.1),
            );

            let mut grid = div()
                .flex_1()
                .p(CONTENT_MARGIN)
                .flex()
                .flex_col()
                .gap(CARD_GAP);
            for row in entries.chunks(LIBRARY_GRID_COLUMNS) {
                grid = grid.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(CARD_GAP)
                        .children(row.iter().map(|entry| {
                            self.render_card(entry, item_width, item_height, cx)
                        })),
                );
            }
            grid.into_any_element()
        } else {
            div()
                .flex_1()
                .p(px(26.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(entries.iter().map(|entry| {
                    let name = entry
                        .path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Untitled")
                        .to_string();
                    let open_path = entry.path.clone();
                    let star_path = entry.path.clone();
                    let metadata = std::fs::metadata(&entry.path).ok();
                    let missing = metadata.is_none();
                    let thumbnail = self.thumbnail(&entry.path, ThumbnailKind::List, cx);
                    let cover: AnyElement = if let Some(image) = thumbnail {
                        img(image)
                            .w(px(40.))
                            .h(px(40.))
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(3.))
                            .into_any_element()
                    } else if missing {
                        Self::icon_tinted(DELETED_FILE_SVG, muted, px(40.)).into_any_element()
                    } else {
                        div().w(px(40.)).h(px(40.)).into_any_element()
                    };
                    let size = metadata
                        .map(|m| {
                            let bytes = m.len();
                            if bytes >= 1024 * 1024 {
                                format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
                            } else {
                                format!("{} KB", bytes / 1024)
                            }
                        })
                        .unwrap_or_else(|| tr("Unknow size").into_owned());
                    div()
                        .id(ElementId::Name(format!("library-list-{}", open_path.display()).into()))
                        .h(px(56.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(6.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .text_color(fg)
                        .hover(|d| d.bg(if dark { rgb(0x2C2C2E) } else { rgb(0xE5E5EA) }))
                        .child(cover)
                        .child(
                            div()
                                .id(ElementId::Name(format!("star-list-{}", star_path.display()).into()))
                                .w(px(20.))
                                .h(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Self::icon_tinted(
                                    if entry.starred { STAR_FILL_SVG } else { STAR_SVG },
                                    if entry.starred { accent } else { muted },
                                    px(14.),
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let path = star_path.clone();
                                    if let Some(entry) =
                                        this.entries.iter_mut().find(|e| e.path == path)
                                    {
                                        entry.starred = !entry.starred;
                                        crate::recents::set_starred(&path, entry.starred);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(div().flex_1().min_w_0().child(name))
                        .child(
                            div()
                                .w(px(80.))
                                .text_right()
                                .text_size(px(12.))
                                .text_color(muted)
                                .child("1/1"),
                        )
                        .child(
                            div()
                                .w(px(80.))
                                .text_right()
                                .text_size(px(12.))
                                .text_color(muted)
                                .child(size),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_document(open_path.clone(), window, cx);
                        }))
                        .into_any_element()
                }))
                .into_any_element()
        };

        let browser_height =
            (f32::from(window.viewport_size().height) - f32::from(TOOLBAR_HEIGHT)).max(0.0);
        div()
            .id("library-browser")
            .flex_1()
            .min_w(BROWSER_MIN)
            .h(px(browser_height))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .text_color(fg)
            .child(content)
    }

}

impl Focusable for LibraryWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LibraryWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.appearance = window.appearance();
        let dark = self.is_dark();
        #[cfg(target_os = "macos")]
        self.glass.sync(
            if self.sidebar_open {
                f32::from(self.sidebar_width)
            } else {
                0.
            },
            window,
            dark,
        );

        let muted: Hsla = if dark { rgb(0x98989D).into() } else { rgb(0x6E6E73).into() };
        // quiet-md Theme::bg_body(): the split content plane is the note
        // itself — pure white in light mode and #1c1c1c in dark mode. The
        // sidebar keeps the gray window surface, so the two stay distinct.
        let pane_bg = if dark { rgb(0x1C1C1C) } else { rgb(0xFFFFFF) };

        let right_pane = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(pane_bg)
            .child(
                div()
                    .h(TOOLBAR_HEIGHT)
                    .flex_none()
                    .pl(if self.sidebar_open { px(10.) } else { px(92.) })
                    .child(self.render_toolbar(cx)),
            )
            .child(self.render_browser(window, cx));

        let mut root = div()
            .id("library-workspace")
            .track_focus(&self.focus)
            .key_context("Library")
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(hsla(0.0, 0.0, 0.0, 0.0))
            .when(self.sidebar_open, |d| d.child(self.render_sidebar(cx)))
            .child(right_pane);

        if self.sidebar_open {
            let (batch_bg, batch_fg, batch_hover_bg): (Hsla, Hsla, Hsla) =
                (hsla(0., 0., 0., 0.0), muted, hsla(0., 0., 0., 0.06));
            root = root.child(
                div()
                    .id("library-batch-tools")
                    .absolute()
                    .left(px(10.))
                    .bottom(px(8.))
                    .w(self.sidebar_width - px(20.))
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(batch_bg)
                    .text_color(batch_fg)
                    .text_size(px(13.))
                    .hover(move |s| s.bg(batch_hover_bg))
                    .on_click(cx.listener(|_, _, _, cx| {
                        crate::batch_window::open_batch_window(cx, None, Vec::new());
                    }))
                    .child(Self::icon_tinted(TOOLS_BATCH_SVG, batch_fg, px(16.)))
                    .child(tr("Batch Processing").into_owned()),
            );
        }

        if self.sidebar_open {
            let resize_accent = if dark { rgb(0x0A84FF) } else { rgb(0x007AFF) };
            root = root.child(
                div()
                    .id("library-sidebar-resize")
                    .group("library-sidebar-resize")
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .left(self.sidebar_width - px(6.))
                    .w(px(15.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .bottom(px(0.))
                            .left(px(5.))
                            .w(px(2.))
                            .rounded(px(1.))
                            .when(self.sidebar_drag, |line| line.bg(resize_accent))
                            .group_hover("library-sidebar-resize", move |line| {
                                line.bg(resize_accent)
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.sidebar_drag = true;
                            cx.notify();
                        }),
                    ),
            );
        }

        if self.sidebar_drag {
            root = root.child(
                deferred(
                    div()
                        .id("library-sidebar-resize-overlay")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                this.sidebar_drag = false;
                                cx.notify();
                                return;
                            }
                            let x = ev.position.x;
                            let max = SIDEBAR_MAX
                                .min(px(f32::from(window.viewport_size().width)) - BROWSER_MIN);
                            this.sidebar_width = x.clamp(SIDEBAR_MIN, max.max(SIDEBAR_MIN));
                            cx.notify();
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_drag = false;
                                cx.notify();
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_drag = false;
                                cx.notify();
                            }),
                        ),
                )
                .with_priority(4),
            );
        }

        root
    }
}
