//! GPUI port of Arc-macOS `LibraryWindowController`.
//!
//! Startup rule is the same as `AppDelegate.applicationDidFinishLaunching`:
//! the library is shown unless the app was launched with a PDF file.

use gpui::prelude::*;
use gpui::*;
use gpui::{InteractiveElement, StatefulInteractiveElement};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::chrome::{chrome_window_options, observe_frame, ChromeOptions};
use crate::i18n::tr;
use crate::tooltip::TipExt;
use crate::window_state::WindowFrameKey;
use arc_pdf_library::RecentEntry;
use arc_pdf_library::{self as thumbnails, ThumbnailKey, ThumbnailKind};
const LIBRARY_GRID_COLUMNS: usize = 4;

fn with_tooltip(
    button: Stateful<Div>,
    label: &'static str,
    shortcut: Option<&str>,
) -> Stateful<Div> {
    button.tip(label, shortcut)
}

use crate::style::{
    small_shadow, toolbar_icon_button, TitleBarExt, BROWSER_MIN, CARD_GAP, CARD_HEIGHT, CARD_WIDTH,
    CONTENT_MARGIN, DELETED_FILE_SVG, LIBRARY_FOLDER_SVG, LIBRARY_RECENT_SVG, LIBRARY_SIDEBAR_SVG,
    LIBRARY_SORT_SVG, LIBRARY_STARRED_SVG, LIST_BULLET_SVG, MODE_PAGES_SVG, SIDEBAR_MAX,
    SIDEBAR_MIN, SIDEBAR_WIDTH, STAR_FILL_SVG, STAR_SVG, TOOLBAR_HEIGHT, TOOLS_BATCH_SVG,
};

/// Window options for documents: draw the toolbar in the macOS titlebar row,
/// clear of the traffic lights, just like the library window.
pub fn pdf_window_options(cx: &App) -> WindowOptions {
    chrome_window_options(
        ChromeOptions {
            frame: Some(WindowFrameKey::Pdf),
            // Hidden natively on macOS; shown on Windows/Linux taskbars.
            title: crate::APP_NAME.into(),
            default_size: size(px(1200.), px(800.)),
            frame_min: size(px(800.), px(600.)),
            window_min_size: None,
            linux_app_id: Some("arc-pdf"),
        },
        cx,
    )
}

/// Open the library in its own window. Callers that replace the last PDF
/// window open this first so a window remains while the old one tears down.
pub fn open_library_window(cx: &mut App) {
    let options = chrome_window_options(
        ChromeOptions {
            frame: Some(WindowFrameKey::Library),
            title: crate::APP_NAME.into(),
            default_size: crate::LIBRARY_DEFAULT_SIZE,
            frame_min: crate::LIBRARY_MIN_SIZE,
            window_min_size: Some(crate::LIBRARY_MIN_SIZE),
            linux_app_id: Some("arc-pdf"),
        },
        cx,
    );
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
    search_focus: FocusHandle,
    search_caret_utf16: usize,
    search_caret_visible: bool,
    search_caret_blink_token: u64,
    search_capture: arc_pdf_canvas::SearchCapture,
    sidebar_open: bool,
    sidebar_width: Pixels,
    entries: Vec<RecentEntry>,
    thumbnails: HashMap<ThumbnailKey, Arc<Image>>,
    thumbnail_pending: RefCell<HashSet<ThumbnailKey>>,
    sidebar_drag: bool,
    chrome: crate::chrome::WindowChrome,
}

impl LibraryWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let appearance = window.appearance();
        window.observe_window_appearance(|_window, _cx| {}).detach();
        observe_frame(WindowFrameKey::Library, window, cx);

        Self {
            appearance,
            focus: cx.focus_handle(),
            source: LibrarySource::Recent,
            style: ViewStyle::Gallery,
            sort: SortOption::ModifiedDate,
            sort_menu_open: false,
            search: String::new(),
            search_focus: cx.focus_handle(),
            search_caret_utf16: 0,
            search_caret_visible: true,
            search_caret_blink_token: 0,
            search_capture: arc_pdf_canvas::new_search_capture(),
            sidebar_open: true,
            sidebar_width: SIDEBAR_WIDTH,
            entries: arc_pdf_library::load(),
            thumbnails: HashMap::new(),
            thumbnail_pending: RefCell::new(HashSet::new()),
            sidebar_drag: false,
            chrome: Default::default(),
        }
    }

    /// Restart the 500ms caret blink loop for the toolbar search field.
    fn start_search_caret_blink(&mut self, cx: &mut Context<Self>) {
        let token = self.search_caret_blink_token.wrapping_add(1);
        self.search_caret_blink_token = token;
        self.search_caret_visible = true;
        cx.notify();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            if let Some(this) = this.upgrade() {
                cx.update_entity(&this, |view: &mut Self, cx| {
                    if view.search_caret_blink_token != token {
                        return;
                    }
                    view.search_caret_visible = !view.search_caret_visible;
                    cx.notify();
                });
            } else {
                break;
            }
        })
        .detach();
    }

    fn stop_search_caret_blink(&mut self) {
        self.search_caret_blink_token = self.search_caret_blink_token.wrapping_add(1);
        self.search_caret_visible = false;
    }

    /// Add a document to the library, matching RecentDocumentsStore's
    /// "most recent first, deduplicated" semantics.
    pub fn add_document(&mut self, path: PathBuf) {
        arc_pdf_library::record(&path);
        self.entries = arc_pdf_library::load();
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
                    arc_pdf_library::record(&path);
                    // Open first so the app keeps a window while the Library
                    // window is being closed.
                    cx.update(|app| crate::tabbed_pdf_window::open_pdf(path.clone(), app));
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
            cx.update(|app| crate::tabbed_pdf_window::open_pdf(path.clone(), app));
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
        let palette = crate::chrome::ChromePalette::new(dark);
        let sidebar_bg = palette.pane_bg;
        let fg = palette.fg;
        let muted = palette.muted;
        let accent = palette.accent;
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
            let text_color = if selected { accent } else { fg };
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
                    .when(selected, |d| {
                        d.bg(selected_bg).font_weight(FontWeight::SEMIBOLD)
                    })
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
                        toolbar_icon_button(
                            "library-sidebar-collapse",
                            LIBRARY_SIDEBAR_SVG,
                            dark,
                            fg,
                        )
                        .no_drag()
                        .text_color(fg)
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

    fn render_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.is_dark();
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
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
                    toolbar_icon_button(
                        "library-sidebar-toggle",
                        LIBRARY_SIDEBAR_SVG,
                        dark,
                        icon_color,
                    )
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
            .child(self.render_search_box(window, cx))
    }

    /// Editable toolbar search field with click-to-position caret and blink.
    fn render_search_box(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let dark = self.is_dark();
        let focused = self.search_focus.is_focused(window);
        let capture = self.search_capture.clone();
        let field = arc_pdf_canvas::editable_search_field(
            "library-search",
            tr("Search Documents").into_owned().into(),
            &self.search,
            self.search_caret_utf16,
            self.search_caret_visible,
            focused,
            dark,
            capture,
        )
        .w(px(180.))
        .no_drag()
        .cursor_text()
        .track_focus(&self.search_focus)
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
            window.focus(&this.search_focus.clone(), cx);
            let click_x = event.position().x;
            let capture = this.search_capture.clone();
            let captured = capture.borrow().clone();
            if let Some(index) =
                library_caret_index_for_click(&this.search, captured.as_ref(), click_x)
            {
                this.search_caret_utf16 = index;
            }
            this.start_search_caret_blink(cx);
        }))
        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
            let key = event.keystroke.key.as_str();
            let modified = event.keystroke.modifiers.modified();
            let mut consumed = true;
            match key {
                "backspace" if !modified => {
                    this.delete_search_codepoint(true);
                    this.start_search_caret_blink(cx);
                }
                "delete" if !modified => {
                    this.delete_search_codepoint(false);
                    this.start_search_caret_blink(cx);
                }

                "left" if !modified => {
                    this.move_search_caret(-1);
                    this.search_caret_visible = true;
                }
                "right" if !modified => {
                    this.move_search_caret(1);
                    this.search_caret_visible = true;
                }
                "home" if !modified => {
                    this.search_caret_utf16 = 0;
                    this.search_caret_visible = true;
                }
                "end" if !modified => {
                    this.search_caret_utf16 = this.search.encode_utf16().count();
                    this.search_caret_visible = true;
                }
                "enter" | "escape" => {
                    window.blur(cx);
                    this.stop_search_caret_blink();
                    cx.notify();
                }
                _ => consumed = false,
            }
            if consumed {
                cx.stop_propagation();
            }
        }));

        let focus = self.search_focus.clone();
        let entity = cx.entity();
        field
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        // The self-painted text view captured its layout;
                        // only register the native text-input handler here.
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .inset(px(0.)),
            )
            .into_any_element()
    }

    fn delete_search_codepoint(&mut self, backward: bool) {
        let units: Vec<u16> = self.search.encode_utf16().collect();
        if units.is_empty() {
            return;
        }
        let at = self.search_caret_utf16.min(units.len());
        let range = if backward {
            let start = at.saturating_sub(1);
            let start = if start > 0 && (0xDC00..=0xDFFF).contains(&units[start]) {
                start.saturating_sub(1)
            } else {
                start
            };
            start..at
        } else {
            let end = (at + 1).min(units.len());
            let end = if end < units.len() && (0xDC00..=0xDFFF).contains(&units[end]) {
                (end + 1).min(units.len())
            } else {
                end
            };
            at..end
        };
        if range.start < range.end {
            let mut next = String::from_utf16_lossy(&units[..range.start]);
            next.push_str(&String::from_utf16_lossy(&units[range.end..]));
            self.search = next;
            self.search_caret_utf16 = range.start;
        }
    }

    fn move_search_caret(&mut self, delta: i32) {
        let units: Vec<u16> = self.search.encode_utf16().collect();
        let at = self.search_caret_utf16 as i32;
        let mut next = (at + delta).clamp(0, units.len() as i32) as usize;
        if delta < 0 && next > 0 && (0xDC00..=0xDFFF).contains(&units[next]) {
            next -= 1;
        }
        self.search_caret_utf16 = next;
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
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        };
        let accent: Hsla = if dark {
            rgb(0x0A84FF).into()
        } else {
            rgb(0x007AFF).into()
        };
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
            .id(ElementId::Name(
                format!("library-card-{}", open_path.display()).into(),
            ))
            .w(item_w)
            .h(item_h)
            .flex_none()
            .rounded(px(5.))
            .cursor_pointer()
            .child(div().h(cover_h).mx(px(16.)).mt(px(10.)).child(cover))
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
                            .id(ElementId::Name(
                                format!("star-{}", star_path.display()).into(),
                            ))
                            .w(px(24.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(Self::icon_tinted(
                                if entry.starred {
                                    STAR_FILL_SVG
                                } else {
                                    STAR_SVG
                                },
                                if entry.starred { accent } else { muted },
                                px(14.),
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = star_path.clone();
                                if let Some(entry) =
                                    this.entries.iter_mut().find(|e| e.path == path)
                                {
                                    entry.starred = !entry.starred;
                                    arc_pdf_library::set_starred(&path, entry.starred);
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
        let muted: Hsla = if dark {
            rgb(0x98989D).into()
        } else {
            rgb(0x6E6E73).into()
        };
        let accent: Hsla = if dark {
            rgb(0x0A84FF).into()
        } else {
            rgb(0x007AFF).into()
        };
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
            let item_width =
                px(((browser_width - margins - gaps) / LIBRARY_GRID_COLUMNS as f32).max(72.0));
            // Give the card extra vertical room so the gap between the cover
            // and the filename stays visible without clipping the metadata row.
            let item_height =
                px(f32::from(item_width) * (f32::from(CARD_HEIGHT) / f32::from(CARD_WIDTH) + 0.1));

            let mut grid = div()
                .flex_1()
                .p(CONTENT_MARGIN)
                .flex()
                .flex_col()
                .gap(CARD_GAP);
            for row in entries.chunks(LIBRARY_GRID_COLUMNS) {
                grid = grid.child(
                    div().flex().flex_row().gap(CARD_GAP).children(
                        row.iter()
                            .map(|entry| self.render_card(entry, item_width, item_height, cx)),
                    ),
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
                        .id(ElementId::Name(
                            format!("library-list-{}", open_path.display()).into(),
                        ))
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
                                .id(ElementId::Name(
                                    format!("star-list-{}", star_path.display()).into(),
                                ))
                                .w(px(20.))
                                .h(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Self::icon_tinted(
                                    if entry.starred {
                                        STAR_FILL_SVG
                                    } else {
                                        STAR_SVG
                                    },
                                    if entry.starred { accent } else { muted },
                                    px(14.),
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let path = star_path.clone();
                                    if let Some(entry) =
                                        this.entries.iter_mut().find(|e| e.path == path)
                                    {
                                        entry.starred = !entry.starred;
                                        arc_pdf_library::set_starred(&path, entry.starred);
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

/// Map a toolbar search click to a UTF-16 caret offset using the layout
/// captured during paint (same font/size as rendering) — gpui-kit flow.
fn library_caret_index_for_click(
    value: &str,
    captured: Option<&(Bounds<Pixels>, gpui::ShapedLine)>,
    click_x: Pixels,
) -> Option<usize> {
    let (bounds, layout) = captured?;
    // Captured bounds are the self-painted text view's own bounds.
    let pointer_x = click_x - bounds.origin.x;
    Some(arc_pdf_canvas::search_caret_index_for_x(value, layout, 0.0, pointer_x))
}

/// Routes printable keys and IME composition into the toolbar search field.
impl EntityInputHandler for LibraryWindow {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        let units: Vec<u16> = self.search.encode_utf16().collect();
        let start = range.start.min(units.len());
        let end = range.end.min(units.len()).max(start);
        *adjusted = Some(start..end);
        Some(String::from_utf16_lossy(&units[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled: bool,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        let at = self.search_caret_utf16;
        Some(UTF16Selection {
            range: at..at,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search_focus.is_focused(window) {
            return;
        }
        let units: Vec<u16> = self.search.encode_utf16().collect();
        let at = self.search_caret_utf16.min(units.len());
        let range = range.unwrap_or(at..at);
        let start = range.start.min(units.len());
        let end = range.end.min(units.len()).max(start);
        let mut next = String::from_utf16_lossy(&units[..start]);
        next.push_str(text);
        next.push_str(&String::from_utf16_lossy(&units[end..]));
        self.search = next;
        self.search_caret_utf16 = start + text.encode_utf16().count();
        self.start_search_caret_blink(cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        _new_text: &str,
        _new_selected: Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if !self.search_focus.is_focused(window) {
            return None;
        }
        Some(Bounds::new(
            gpui::point(
                element_bounds.origin.x + px(30.),
                element_bounds.origin.y + px(6.),
            ),
            gpui::size(px(1.), px(20.)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let captured = self.search_capture.borrow().clone();
        library_caret_index_for_click(&self.search, captured.as_ref(), point.x)
    }

    fn accepts_text_input(&self, window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.search_focus.is_focused(window)
    }
}

impl Focusable for LibraryWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl crate::chrome::ChromeHost for LibraryWindow {
    fn chrome_split_width(&self, edge: crate::chrome::PaneEdge) -> Pixels {
        match edge {
            crate::chrome::PaneEdge::Left => self.sidebar_width,
            crate::chrome::PaneEdge::Right => px(0.),
        }
    }

    fn chrome_split_spec(&self, edge: crate::chrome::PaneEdge) -> crate::chrome::SplitSpec {
        crate::chrome::SplitSpec {
            edge,
            min: SIDEBAR_MIN,
            max: SIDEBAR_MAX,
            center_min: BROWSER_MIN,
        }
    }

    fn chrome_center_min(&self) -> Pixels {
        BROWSER_MIN
    }

    fn chrome_dragging(&self) -> Option<crate::chrome::PaneEdge> {
        self.sidebar_drag.then_some(crate::chrome::PaneEdge::Left)
    }

    fn chrome_begin_drag(&mut self, _edge: crate::chrome::PaneEdge, cx: &mut Context<Self>) {
        self.sidebar_drag = true;
        cx.notify();
    }

    fn chrome_end_drag(&mut self, cx: &mut Context<Self>) {
        self.sidebar_drag = false;
        cx.notify();
    }

    fn chrome_set_width(
        &mut self,
        _edge: crate::chrome::PaneEdge,
        width: Pixels,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_width = width;
        cx.notify();
    }
}

impl Render for LibraryWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.appearance = window.appearance();
        let dark = self.is_dark();
        let palette = crate::chrome::ChromePalette::new(dark);
        self.chrome.glass.sync(
            if self.sidebar_open {
                f32::from(self.sidebar_width)
            } else {
                0.
            },
            0.,
            window,
            dark,
        );

        let muted = palette.muted;
        // The content plane stays opaque; the sidebar shows native glass.
        let pane_bg = palette.content_bg;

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
                    .child(self.render_toolbar(window, cx)),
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
            .bg(palette.workspace_bg)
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
            let accent = crate::chrome::ChromePalette::new(dark).accent;
            root = root.child(crate::chrome::resize_strip::<Self>(
                "library-sidebar-resize",
                crate::chrome::PaneEdge::Left,
                self.sidebar_width,
                self.sidebar_drag,
                accent,
                cx,
            ));
        }

        if self.sidebar_drag {
            root = root.child(crate::chrome::resize_overlay::<Self>(cx));
        }

        root
    }
}
