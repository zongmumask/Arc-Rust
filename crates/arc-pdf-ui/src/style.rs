//! Shared GPUI styling and layout constants for the Arc PDF windows.

use gpui::*;

pub(super) const PLACEHOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/placeholder.svg");
pub(super) const LIBRARY_SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/library_sidebar.svg");
pub(super) const LIBRARY_RECENT_SVG: &[u8] = include_bytes!("../../../assets/svg/library_recent.svg");
pub(super) const LIBRARY_STARRED_SVG: &[u8] = include_bytes!("../../../assets/svg/library_starred.svg");
pub(super) const LIBRARY_FOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/library_folder.svg");
pub(super) const LIBRARY_SORT_SVG: &[u8] = include_bytes!("../../../assets/svg/library_sort_arrows.svg");
pub(super) const LIBRARY_SEARCH_SVG: &[u8] = include_bytes!("../../../assets/svg/library_search.svg");
pub(super) const MODE_PAGES_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_pages.svg");
pub(super) const TOOLS_BATCH_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_batch.svg");
pub(super) const LIST_BULLET_SVG: &[u8] = include_bytes!("../../../assets/svg/list_bullet.svg");
pub(super) const STAR_SVG: &[u8] = include_bytes!("../../../assets/svg/star.svg");
pub(super) const STAR_FILL_SVG: &[u8] = include_bytes!("../../../assets/svg/star_fill.svg");

// PDF window toolbar icons, ported from Arc-macOS Quill/Resources/SVG.
pub(super) const PDF_SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_sidebar.svg");
pub(super) const PDF_HOME_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_home.svg");
pub(super) const PDF_INSPECTOR_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_inspector.svg");
pub(super) const PDF_SAVE_SVG: &[u8] = include_bytes!("../../../assets/svg/export.svg");
pub(super) const PDF_READ_SVG: &[u8] = include_bytes!("../../../assets/svg/cursor_arrow.svg");
pub(super) const PDF_WATERMARK_SVG: &[u8] = include_bytes!("../../../assets/svg/edit_watermark.svg");
pub(super) const PDF_TEXT_SVG: &[u8] = include_bytes!("../../../assets/svg/text.svg");

/// Arc-macOS LibraryWindowController-aligned layout constants.
pub const LIBRARY_DEFAULT_SIZE: Size<Pixels> = Size {
    width: px(1200.),
    height: px(700.),
};
pub const LIBRARY_MIN_SIZE: Size<Pixels> = Size {
    width: px(1000.),
    height: px(600.),
};

// Mirrors LibrarySplitViewController.LayoutConstants and
// DocumentBrowserController.Layout (Arc-macOS).
pub(super) const SIDEBAR_MIN: Pixels = px(180.);
pub(super) const SIDEBAR_MAX: Pixels = px(400.);
pub(super) const SIDEBAR_WIDTH: Pixels = px(220.);
pub(super) const BROWSER_MIN: Pixels = px(400.);
pub(super) const CONTENT_MARGIN: Pixels = px(36.);
pub(super) const CARD_WIDTH: Pixels = px(180.);
pub(super) const CARD_HEIGHT: Pixels = px(270.);
pub(super) const CARD_GAP: Pixels = px(20.);
pub(super) const TOOLBAR_HEIGHT: Pixels = px(52.);
/// Shared icon metrics for every toolbar icon button in the app.
pub(super) const TOOLBAR_ICON_SIZE: Pixels = px(18.);
pub(super) const TOOLBAR_BUTTON_SIZE: Pixels = px(30.);

pub(super) fn toolbar_icon_button(
    id: &'static str,
    icon: &'static [u8],
    dark: bool,
    color: Hsla,
) -> Stateful<Div> {
    // Quiet.md's ghost buttons: no fill at rest, a quiet wash under the pointer.
    let hover_bg = if dark {
        hsla(1., 1., 1., 0.08)
    } else {
        hsla(0., 0., 0., 0.04)
    };
    div()
        .id(id)
        .size(TOOLBAR_BUTTON_SIZE)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |d| d.bg(hover_bg))
        // GPUI paints an SVG only when the svg element itself has a text
        // colour; a colour set on the parent button is not enough.
        .child(svg().data(icon).size(TOOLBAR_ICON_SIZE).text_color(color))
}

/// macOS workspace-toolbar style: shared toolbar icon plus a 13pt label.
pub(super) fn toolbar_label_button(
    id: &'static str,
    icon: &'static [u8],
    label: &str,
    dark: bool,
    color: Hsla,
) -> Stateful<Div> {
    let hover_bg = if dark {
        hsla(1., 1., 1., 0.08)
    } else {
        hsla(0., 0., 0., 0.04)
    };
    div()
        .id(id)
        .h(px(30.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(color)
        .hover(move |d| d.bg(hover_bg))
        .child(svg().data(icon).size(TOOLBAR_ICON_SIZE).text_color(color))
        .child(label.to_string())
}

pub(super) fn small_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.15),
        offset: point(px(0.), px(0.)),
        blur_radius: px(5.),
        spread_radius: px(0.),
        inset: false,
    }]
}
