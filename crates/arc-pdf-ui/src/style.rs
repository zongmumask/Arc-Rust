//! Shared GPUI styling and layout constants for the Arc PDF windows.

use gpui::*;

pub(super) const PLACEHOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/placeholder.svg");
pub(super) const DELETED_FILE_SVG: &[u8] = include_bytes!("../../../assets/svg/deleted_file.svg");
pub(super) const LIBRARY_SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/library_sidebar.svg");
pub(super) const LIBRARY_RECENT_SVG: &[u8] = include_bytes!("../../../assets/svg/library_recent.svg");
pub(super) const LIBRARY_STARRED_SVG: &[u8] = include_bytes!("../../../assets/svg/library_starred.svg");
pub(super) const LIBRARY_FOLDER_SVG: &[u8] = include_bytes!("../../../assets/svg/library_folder.svg");
pub(super) const DELETE_SVG: &[u8] = include_bytes!("../../../assets/svg/delete.svg");
pub(super) const LIBRARY_SORT_SVG: &[u8] = include_bytes!("../../../assets/svg/library_sort_arrows.svg");
pub(super) const LIBRARY_SEARCH_SVG: &[u8] = include_bytes!("../../../assets/svg/library_search.svg");
pub(super) const MODE_PAGES_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_pages.svg");
pub(super) const TOOLS_BATCH_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_batch.svg");
pub(super) const LIST_BULLET_SVG: &[u8] = include_bytes!("../../../assets/svg/list_bullet.svg");
pub(super) const STAR_SVG: &[u8] = include_bytes!("../../../assets/svg/star.svg");
pub(super) const STAR_FILL_SVG: &[u8] = include_bytes!("../../../assets/svg/star_fill.svg");

// PDF window toolbar icons, ported from Arc-macOS Quill/Resources/SVG.
pub(super) const PDF_SIDEBAR_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_sidebar.svg");
pub(super) const PDF_AI_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_ai.svg");
pub(super) const PDF_HOME_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_home.svg");
pub(super) const PDF_MARKUP_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
pub(super) const PDF_EDIT_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_edit.svg");
pub(super) const PDF_FILLSIGN_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_fillsign.svg");
pub(super) const PDF_PAGES_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_pages.svg");
pub(super) const PDF_TOOLS_SVG: &[u8] = include_bytes!("../../../assets/svg/mode_tools.svg");
pub(super) const TOOLS_OCR_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_ocr.svg");
pub(super) const TOOLS_MERGE_SVG: &[u8] = include_bytes!("../../../assets/svg/tools_merge.svg");
pub(super) const EDIT_WATERMARK_SVG: &[u8] = include_bytes!("../../../assets/svg/edit_watermark.svg");
pub(super) const PDF_SHARE_SVG: &[u8] = include_bytes!("../../../assets/svg/toolbar_share.svg");
pub(super) const PDF_CHEVRON_SVG: &[u8] = include_bytes!("../../../assets/svg/arrow_down.svg");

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
pub(super) const TOOLBAR_ICON_SIZE: Pixels = px(22.);
pub(super) const TOOLBAR_BUTTON_SIZE: Pixels = px(30.);

// quiet-md's titlebar geometry: the sidebar header owns the traffic-light
// clearance while it is open; the document header starts just inside it.
#[cfg(target_os = "macos")]
pub(super) const TRAFFIC_LIGHTS_W: Pixels = px(92.);
#[cfg(not(target_os = "macos"))]
pub(super) const TRAFFIC_LIGHTS_W: Pixels = px(12.);
pub(super) const HEADER_CONTENT_INSET: Pixels = px(18.);

/// Window chrome that behaves like a native titlebar (quiet-md's model):
/// a press drags the window, a double press zooms it; controls opt out.
pub(super) trait TitleBarExt: InteractiveElement + Sized {
    fn title_bar(self) -> Self {
        #[cfg(target_os = "windows")]
        {
            self.occlude().window_control_area(WindowControlArea::Drag)
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.on_mouse_down(MouseButton::Left, |ev, window, _| match ev.click_count {
                1 => window.start_window_move(),
                2 => window.titlebar_double_click(),
                _ => {}
            })
        }
    }

    fn no_drag(self) -> Self {
        #[cfg(target_os = "windows")]
        let element = self.occlude();
        #[cfg(not(target_os = "windows"))]
        let element = self;
        element.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}

impl<E: InteractiveElement> TitleBarExt for E {}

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

/// Toolbar toggle with the selected wash used by macOS work-mode buttons.
pub(super) fn toolbar_toggle_button(
    id: &'static str,
    icon: &'static [u8],
    dark: bool,
    color: Hsla,
    active: bool,
) -> Stateful<Div> {
    let button = toolbar_icon_button(id, icon, dark, color);
    if active {
        button.bg(if dark {
            hsla(1., 1., 1., 0.12)
        } else {
            hsla(0., 0., 0., 0.08)
        })
    } else {
        button
    }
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

/// Floating status/draft panel anchored at the workspace's bottom-left.
/// Shared by the link, fill & sign, form field and image draft panels.
pub(super) fn floating_panel(id: &'static str, border: Rgba, max_width: Pixels) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .bottom(px(16.))
        .left(px(16.))
        .max_w(max_width)
        .p(px(10.))
        .bg(hsla(0.0, 0.0, 0.14, 0.96))
        .border_1()
        .border_color(border)
        .rounded(px(6.))
}

/// Small cyan caption at the top of a floating panel.
pub(super) fn floating_panel_header(text: impl IntoElement) -> Div {
    div().text_xs().text_color(rgb(0x99_cccccc)).child(text)
}

/// Truncated main line of a floating panel.
pub(super) fn floating_panel_value(value: impl IntoElement) -> Div {
    div()
        .mt(px(6.))
        .max_w(px(380.))
        .truncate()
        .text_sm()
        .child(value)
}

/// Small grey hint line at the bottom of a floating panel.
pub(super) fn floating_panel_hint(text: impl IntoElement) -> Div {
    div().mt(px(4.)).text_xs().text_color(rgb(0x99_999999)).child(text)
}

/// Common popover surface: inverted fill, hairline border and soft shadow.
/// Takes a positioned `Div` so callers keep their layout chain intact.
pub(super) fn menu_surface(d: Stateful<Div>, dark: bool, radius: Pixels) -> Stateful<Div> {
    d.rounded(radius)
        .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
        .border_1()
        .border_color(if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) })
        .shadow(small_shadow())
}
