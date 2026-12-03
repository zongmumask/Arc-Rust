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

pub(super) fn toolbar_icon_button(
    id: &'static str,
    icon: &'static [u8],
    dark: bool,
) -> Stateful<Div> {
    // Quiet.md's ghost buttons: no fill at rest, a quiet wash under the pointer.
    let hover_bg = if dark {
        hsla(1., 1., 1., 0.08)
    } else {
        hsla(0., 0., 0., 0.04)
    };
    div()
        .id(id)
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |d| d.bg(hover_bg))
        .child(svg().data(icon).size(px(16.)))
}

pub(super) fn action_button(id: &'static str, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.))
        .py(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(0x0088_8888))
        .cursor_pointer()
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
