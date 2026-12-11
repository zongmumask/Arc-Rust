//! Self-drawn context menu, mirroring ArcPDF-macOS `PDFView.menu(for:)`.
//!
//! The macOS original returns an `NSMenu`; GPUI has no public right-click menu
//! API, so the same items are drawn as an overlay with the same styling.

use gpui::prelude::*;
use gpui::{
    div, px, rgb, AnyElement, Context, ElementId, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window,
};

use crate::i18n::tr;
use crate::style::small_shadow;

/// One context-menu entry.
#[derive(Clone)]
pub(crate) enum ContextMenuItem {
    Separator,
    Action {
        id: &'static str,
        label: SharedString,
        shortcut: &'static str,
        checked: bool,
        has_submenu: bool,
    },
}

impl ContextMenuItem {
    pub(crate) fn action(id: &'static str, key: &'static str) -> Self {
        Self::Action {
            id,
            label: tr(key).into_owned().into(),
            shortcut: "",
            checked: false,
            has_submenu: false,
        }
    }

    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        if let Self::Action { label: slot, .. } = &mut self {
            *slot = label.into();
        }
        self
    }

    pub(crate) fn shortcut(mut self, shortcut: &'static str) -> Self {
        if let Self::Action { shortcut: slot, .. } = &mut self {
            *slot = shortcut;
        }
        self
    }

    pub(crate) fn checked(mut self, checked: bool) -> Self {
        if let Self::Action { checked: slot, .. } = &mut self {
            *slot = checked;
        }
        self
    }

    pub(crate) fn submenu(mut self) -> Self {
        if let Self::Action { has_submenu, .. } = &mut self {
            *has_submenu = true;
        }
        self
    }
}

/// State needed to build the menu for the current right-click.
#[derive(Clone, Default)]
pub(crate) struct ContextMenuState {
    pub(crate) selected_text: Option<SharedString>,
    pub(crate) has_document_url: bool,
    pub(crate) single_page: bool,
    pub(crate) two_pages: bool,
}

impl ContextMenuState {
    fn items(&self) -> Vec<ContextMenuItem> {
        let mut items = Vec::new();
        if let Some(text) = &self.selected_text {
            let count = text.chars().count();
            let truncated: String = text.chars().take(20).collect();
            let word = format!("{}{}", truncated, if count > 20 { "…" } else { "" });
            let fill = |key: &'static str, value: &str| -> String {
                tr(key).trim_end().replace("%@", value)
            };
            items.push(
                ContextMenuItem::action("context-lookup", "Look Up")
                    .label(fill("Look Up", &word)),
            );
            items.push(
                ContextMenuItem::action("context-translate", "Translate")
                    .label(fill("Translate", &word)),
            );
            let engine = if search_engine_is_cn() { "百度" } else { "Google" };
            items.push(
                ContextMenuItem::action("context-search", "Search with")
                    .label(fill("Search with", engine)),
            );
            items.push(ContextMenuItem::action("context-copy", "Copy").shortcut("⌘C"));
            items.push(ContextMenuItem::Separator);
        }
        items.push(
            ContextMenuItem::action("context-single-page", "Single Page Continuous")
                .shortcut("⌘1")
                .checked(self.single_page),
        );
        items.push(
            ContextMenuItem::action("context-two-pages", "Two Pages Continuous")
                .shortcut("⌘2")
                .checked(self.two_pages),
        );
        items.push(ContextMenuItem::Separator);
        items.push(ContextMenuItem::action("context-fit-page", "Fit Page"));
        items.push(ContextMenuItem::action("context-fit-width", "Fit Width"));
        items.push(ContextMenuItem::Separator);
        items.push(ContextMenuItem::action("context-print", "Print").shortcut("⌘P"));
        items.push(ContextMenuItem::action("context-finder", "Show in Finder"));
        if self.has_document_url {
            items.push(ContextMenuItem::Separator);
            items.push(ContextMenuItem::action("context-share", "Share").submenu());
        }
        items
    }
}

#[cfg(target_os = "macos")]
fn search_engine_is_cn() -> bool {
    sys_locale::get_locale()
        .unwrap_or_default()
        .to_ascii_uppercase()
        .contains("CN")
}

#[cfg(not(target_os = "macos"))]
fn search_engine_is_cn() -> bool {
    false
}

/// Open the selected text in the region-appropriate search engine.
pub(crate) fn open_web_search(text: &str) {
    let encoded: String = text
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    let url = if search_engine_is_cn() {
        format!("https://www.baidu.com/s?wd={encoded}")
    } else {
        format!("https://www.google.com/search?q={encoded}")
    };
    #[cfg(target_os = "macos")]
    crate::platform::native_open_url(&url);
    #[cfg(not(target_os = "macos"))]
    let _ = url;
}

/// Render the menu overlay at `position` (window coordinates).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_context_menu<T: 'static>(
    state: &ContextMenuState,
    position: gpui::Point<gpui::Pixels>,
    dark: bool,
    cx: &mut Context<T>,
    on_action: impl Fn(&mut T, &'static str, &mut Window, &mut Context<T>) + Clone + 'static,
) -> AnyElement {
    let border = if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) };
    let bg = if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) };
    let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
    let muted = if dark { rgb(0x98989D) } else { rgb(0x6E6E73) };
    let hover_bg = if dark { rgb(0x3A3A3C) } else { rgb(0xE5E5EA) };

    let mut column = div()
        .id("pdf-context-menu")
        .absolute()
        .left(position.x)
        .top(position.y)
        .min_w(px(220.))
        .max_w(px(320.))
        .flex()
        .flex_col()
        .p(px(4.))
        .rounded(px(8.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .shadow(small_shadow())
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    for item in state.items() {
        match item {
            ContextMenuItem::Separator => {
                column = column.child(
                    div()
                        .h(px(1.))
                        .my(px(4.))
                        .mx(px(6.))
                        .bg(border)
                        .into_any_element(),
                );
            }
            ContextMenuItem::Action {
                id,
                label,
                shortcut,
                checked,
                has_submenu,
            } => {
                let handler = on_action.clone();
                column = column.child(
                    div()
                        .id(ElementId::Name(id.into()))
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .gap(px(8.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            handler(this, id, window, cx);
                        }))
                        .child(
                            div()
                                .w(px(14.))
                                .text_color(muted)
                                .child(if checked { "✓" } else { "" }.to_string()),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(div().text_color(muted).text_size(px(11.)).child(shortcut))
                        .when(has_submenu, |d| d.child(div().text_color(muted).child("›")))
                        .into_any_element(),
                );
            }
        }
    }

    column.into_any_element()
}
