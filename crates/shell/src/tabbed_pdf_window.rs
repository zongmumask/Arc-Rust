//! Window-level document tabs, mirroring macOS `PDFWindowController`'s native
//! window tab group: one `PdfWindow` per document, grouped in one GPUI window.

use crate::pdf_window::PdfWindow;
use gpui::prelude::*;
use gpui::{
    div, px, rgb, svg, AnyElement, App, Context, Entity, Pixels, Render, Window, WindowAppearance,
    WindowHandle,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const TAB_BAR_HEIGHT: Pixels = px(34.);
const TAB_BAR_MARGIN: Pixels = px(20.);
const TAB_HEIGHT: Pixels = px(26.);
const TAB_GAP: Pixels = px(3.);
const TAB_INSET: Pixels = px(6.);
const TAB_CLOSE_SVG: &[u8] = include_bytes!("../../../assets/svg/tab_close.svg");
const TAB_TITLE_MAX_CHARS: usize = 30;

thread_local! {
    static TABBED_PDF_WINDOW: RefCell<Option<WindowHandle<TabbedPdfWindow>>> =
        const { RefCell::new(None) };
}

pub(crate) struct TabbedPdfWindow {
    tabs: Vec<Entity<PdfWindow>>,
    active: usize,
}

impl TabbedPdfWindow {
    fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
        }
    }

    pub(crate) fn observe_window_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::chrome::observe_frame(crate::window_state::WindowFrameKey::Pdf, window, cx);

        // The host owns the window close; defer to the active document's
        // existing save-then-close flow, matching macOS windowShouldClose.
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, app| {
            let Some(this) = weak.upgrade() else {
                return true;
            };
            let active = this.read(app).active;
            let Some(tab) = this.read(app).tabs.get(active).cloned() else {
                return true;
            };
            if tab.read(app).is_saving() {
                return false;
            }
            let handle = window.window_handle();
            app.spawn(async move |app| {
                let actor = tab.read_with(app, |tab, _| tab.actor());
                let dirty = matches!(actor.is_dirty().await, Ok(Ok(true)));
                if !dirty {
                    let _ = app.update_window(handle, |_, window, _| window.remove_window());
                    return;
                }
                tab.update(app, |tab, cx| tab.mark_close_after_save(cx));
                let _ = app.update_window(handle, |_, window, cx| {
                    tab.update(cx, |tab, cx| tab.save(window, cx));
                });
            })
            .detach();
            false
        });
    }

    fn add_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let zoom = crate::settings::default_page_zoom();
        let tab = cx.new(|cx| PdfWindow::new(path, cx));
        match zoom {
            crate::settings::DefaultPageZoom::FitWidth => {
                tab.update(cx, |tab, cx| {
                    tab.reader.update(cx, |reader, cx| reader.set_fit_width(cx))
                });
            }
            crate::settings::DefaultPageZoom::FitPage => {
                tab.update(cx, |tab, cx| {
                    tab.reader.update(cx, |reader, cx| reader.set_fit_page(cx))
                });
            }
        }
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        cx.notify();
    }

    /// Open a path in this window: reuse the tab when the document is already
    /// open, otherwise append a new tab like AppKit's tab group.
    pub(crate) fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.read(cx).path() == path.as_path())
        {
            self.select_tab(index, cx);
            return;
        }
        self.add_tab(path, cx);
    }

    fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() && self.active != index {
            self.active = index;
            cx.notify();
        }
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() > 1 {
            self.tabs.remove(index);
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len() - 1;
            } else if index < self.active {
                self.active -= 1;
            }
            cx.notify();
            return;
        }
        crate::platform::native_close(window);
    }

    pub(crate) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active;
        self.close_tab(active, window, cx);
    }
}

fn tab_title(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".to_string())
}

fn truncate_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let left = keep / 2;
    let right = keep - left;
    let prefix: String = chars[..left].iter().collect();
    let suffix: String = chars[chars.len() - right..].iter().collect();
    format!("{prefix}…{suffix}")
}

impl TabbedPdfWindow {
    /// Tab strip is rendered by the host and handed to the active `PdfWindow`,
    /// so it sits below the PDF toolbar like macOS's native tab bar.
    pub(crate) fn render_tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let bar_bg = if dark { rgb(0x2C2E2D) } else { rgb(0xE4E5E6) };
        let tab_bg = if dark { rgb(0x454947) } else { rgb(0xFFFFFF) };
        let active_text = if dark { rgb(0xF2F3F2) } else { rgb(0x1D1D1F) };
        let muted = if dark { rgb(0xA8ABAA) } else { rgb(0x6E6E73) };
        let hover_bg = if dark { rgb(0x3A3D3B) } else { rgb(0xF3F3F4) };

        div()
            .id("pdf-document-tabs")
            .h(TAB_BAR_HEIGHT)
            .mx(TAB_BAR_MARGIN)
            .rounded(px(16.))
            .flex_none()
            .flex()
            .items_center()
            .gap(TAB_GAP)
            .px(TAB_INSET)
            .bg(bar_bg)
            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                let title = truncate_middle(&tab_title(tab.read(cx).path()), TAB_TITLE_MAX_CHARS);
                let selected = index == self.active;
                div()
                    .id(("pdf-document-tab", index))
                    .flex_1()
                    .min_w(px(0.))
                    .h(TAB_HEIGHT)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(px(13.))
                    .bg(if selected { tab_bg } else { bar_bg })
                    .hover(move |d| if selected { d } else { d.bg(hover_bg) })
                    .text_size(px(11.))
                    .text_color(if selected { active_text } else { muted })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.select_tab(index, cx)))
                    .child(
                        div()
                            .id(("pdf-document-tab-close", index))
                            .w(px(18.))
                            .h(px(18.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(index, window, cx);
                            }))
                            .child(
                                svg()
                                    .data(TAB_CLOSE_SVG)
                                    .size(px(12.))
                                    .text_color(if selected { active_text } else { muted }),
                            ),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .flex_1()
                            .flex()
                            .justify_center()
                            .text_center()
                            .truncate()
                            .child(title),
                    )
                    .child(div().w(px(18.)).flex_none())
                    .into_any_element()
            }))
            .into_any_element()
    }
}

impl Render for TabbedPdfWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(tab) = self.tabs.get(self.active).cloned() {
            if self.tabs.len() > 1 {
                let tabs = self.render_tabs(window, cx);
                tab.update(cx, |tab, _| tab.set_tab_bar(tabs));
            } else {
                tab.update(cx, |tab, _| tab.clear_tab_bar());
            }
            div()
                .id("tabbed-pdf-window")
                .relative()
                .size_full()
                .child(tab)
        } else {
            div().id("tabbed-pdf-window").relative().size_full()
        }
    }
}

/// Open `path` in the current PDF window's tab group, creating the window when
/// no live PDF window exists. Same-document requests activate their tab.
pub(crate) fn open_pdf(path: PathBuf, cx: &mut App) {
    if let Some(handle) = TABBED_PDF_WINDOW.with(|slot| *slot.borrow()) {
        let pending = path.clone();
        let updated = handle.update(cx, |this, window, cx| {
            this.open_path(pending, cx);
            window.activate_window();
        });
        if updated.is_ok() {
            return;
        }
        TABBED_PDF_WINDOW.with(|slot| *slot.borrow_mut() = None);
    }

    let initial_path = path.clone();
    let result = cx.open_window(crate::library::pdf_window_options(cx), move |window, cx| {
        let view = cx.new(|cx| {
            let mut this = TabbedPdfWindow::new();
            this.add_tab(initial_path.clone(), cx);
            this
        });
        view.update(cx, |this, cx| this.observe_window_bounds(window, cx));
        view
    });
    if let Ok(handle) = result {
        TABBED_PDF_WINDOW.with(|slot| *slot.borrow_mut() = Some(handle));
    }
}
