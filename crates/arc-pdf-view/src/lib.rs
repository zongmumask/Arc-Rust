//! GPUI view layer: `PdfView` (layout, scroll, visibility) and `PageView`
//! (per-page preview/tiles). Rendering orchestration lives in arc-pdf-runtime.

mod annotation_layer;
mod navigation;
mod page_view;
mod pdf_view;
mod text_edit_session;
mod tool_state;
pub mod tooltip;

pub use annotation_layer::{AnnotationLayerKey, AnnotationLayerSnapshot, AnnotationRepresentation, AnnotationSelection};
pub use navigation::{NavigationEvent, NavigationPanel, NavigationPanelChanged, NavigationPanelState};
pub use page_view::PageView;
pub use pdf_view::{
    AnnotationEdited, AnnotationPanelRequested, AnnotationSelected, AnnotationSelectionCleared,
    EditActionRequested, EditPhase, FillSignActionRequested, InkDragCommitted, PageFlightSource,
    PageIndicatorRequested, PageResourcesReleased, PdfView, SelectionChanged, SelectionCommitted,
};
pub use text_edit_session::TextEditSession;
pub use tool_state::{ActiveSession, SwitchReceipt, ToolKind, ToolState, WorkMode};

/// Shared search-field icon for the Library toolbar and every navigation tab.
const NAV_SEARCH_FIELD_SVG: &[u8] = include_bytes!("../../../assets/svg/nav_search.svg");

/// Renders the unified search field. The Library toolbar uses this static
/// shell; navigation panes use [`search_field_with_caret`], which also paints
/// a caret and an IME composing string (the `NSSearchField` equivalent).
pub fn search_field(
    id: &'static str,
    placeholder: impl Into<gpui::SharedString>,
    value: &str,
    dark: bool,
) -> gpui::Stateful<gpui::Div> {
    search_field_with_caret(id, placeholder, value, None, None, dark)
}

/// Search field shell with an editable presentation. `caret_utf16 = None`
/// keeps the original static look; `Some` paints the caret and splits the
/// value at that UTF-16 offset so composing text can be shown in place.
pub fn search_field_with_caret(
    id: &'static str,
    placeholder: impl Into<gpui::SharedString>,
    value: &str,
    caret_utf16: Option<usize>,
    marked: Option<&str>,
    dark: bool,
) -> gpui::Stateful<gpui::Div> {
    use gpui::{
        div, px, rgb, svg, FontWeight, Hsla, InteractiveElement, ParentElement, Styled,
    };

    let (bg, border, icon, muted, text, caret_color): (
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
        Hsla,
    ) = if dark {
        (
            rgb(0x202323).into(),
            rgb(0x3C4242).into(),
            rgb(0x9B9C9C).into(),
            rgb(0x8F9191).into(),
            rgb(0xE7E7E7).into(),
            rgb(0x0A84FF).into(),
        )
    } else {
        (
            rgb(0xF2F2F7).into(),
            rgb(0xD6D6D8).into(),
            rgb(0x8E8E93).into(),
            rgb(0x8E8E93).into(),
            rgb(0x1D1D1F).into(),
            rgb(0x007AFF).into(),
        )
    };
    let placeholder: gpui::SharedString = placeholder.into();

    let mut field = div()
        .id(id)
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .rounded(px(16.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .child(svg().data(NAV_SEARCH_FIELD_SVG).size(px(18.)).text_color(icon));

    match caret_utf16 {
        None => {
            let empty = value.is_empty();
            field = field.text_color(if empty { muted } else { text }).child(if empty {
                placeholder
            } else {
                value.into()
            });
        }
        Some(offset) => {
            let units: Vec<u16> = value.encode_utf16().collect();
            let at = offset.min(units.len());
            let before = String::from_utf16_lossy(&units[..at]);
            let after = String::from_utf16_lossy(&units[at..]);
            let composing = marked.unwrap_or("");
            let empty = before.is_empty() && after.is_empty() && composing.is_empty();
            field = field
                .text_color(text)
                .child(
                    div()
                        .min_w(px(0.))
                        .flex_1()
                        .truncate()
                        .child(if empty {
                            div().text_color(muted).child(placeholder)
                        } else {
                            div().child(before)
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(caret_color)
                        .underline()
                        .child(composing.to_string()),
                )
                .child(div().w(px(1.)).h(px(16.)).flex_none().bg(caret_color))
                .child(div().min_w(px(0.)).flex_1().truncate().child(after));
        }
    }
    field
}
