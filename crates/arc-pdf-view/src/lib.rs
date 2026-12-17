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

/// Renders the unified search field. Only the visual shell lives here; callers
/// attach their own key handling, so Library, Search, Outline, Bookmark and
/// Annotations keep their existing behaviour.
pub fn search_field(
    id: &'static str,
    placeholder: impl Into<gpui::SharedString>,
    value: &str,
    dark: bool,
) -> gpui::Stateful<gpui::Div> {
    use gpui::{
        div, px, rgb, svg, FontWeight, Hsla, InteractiveElement, ParentElement, Styled,
    };

    let (bg, border, icon, muted, text): (Hsla, Hsla, Hsla, Hsla, Hsla) = if dark {
        (
            rgb(0x202323).into(),
            rgb(0x3C4242).into(),
            rgb(0x9B9C9C).into(),
            rgb(0x8F9191).into(),
            rgb(0xE7E7E7).into(),
        )
    } else {
        (
            rgb(0xF2F2F7).into(),
            rgb(0xD6D6D8).into(),
            rgb(0x8E8E93).into(),
            rgb(0x8E8E93).into(),
            rgb(0x1D1D1F).into(),
        )
    };
    let empty = value.is_empty();
    let content = if empty {
        placeholder.into()
    } else {
        gpui::SharedString::from(value)
    };

    div()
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
        .text_color(if empty { muted } else { text })
        .child(svg().data(NAV_SEARCH_FIELD_SVG).size(px(18.)).text_color(icon))
        .child(content)
}
