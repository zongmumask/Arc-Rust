//! GPUI view layer: `PdfView` (layout, scroll, visibility) and `PageView`
//! (per-page preview/tiles). Rendering orchestration lives in arc-pdf-worker.

mod annotation_layer;
mod navigation_event;
mod page_view;
mod pdf_view;
mod text_edit_session;
mod tool_state;
pub mod tooltip;

pub use annotation_layer::{
    AnnotationLayerKey, AnnotationLayerSnapshot, AnnotationRepresentation, AnnotationSelection,
};
pub use navigation_event::NavigationEvent;
pub use page_view::{image_from_raster, PageView};
pub use pdf_view::{
    AnnotationEdited, AnnotationPanelRequested, AnnotationSelected, AnnotationSelectionCleared,
    EditActionRequested, EditPhase, FillSignActionRequested, InkDragCommitted, LinkActivated,
    PageFlightSource,
    PageIndicatorRequested, PageResourcesReleased, PdfView, SelectionChanged, SelectionCommitted,
    VisiblePageChanged,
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
    search_field_with_caret(id, placeholder, value, None, None, true, dark)
}

/// Search field shell with an editable presentation. `caret_utf16 = None`
/// keeps the original static look; `Some` paints the caret and splits the
/// value at that UTF-16 offset so composing text can be shown in place.
/// `caret_visible` drives the blink animation (false hides the caret).
pub fn search_field_with_caret(
    id: &'static str,
    placeholder: impl Into<gpui::SharedString>,
    value: &str,
    caret_utf16: Option<usize>,
    marked: Option<&str>,
    caret_visible: bool,
    dark: bool,
) -> gpui::Stateful<gpui::Div> {
    use gpui::{div, px, rgb, svg, FontWeight, Hsla, InteractiveElement, ParentElement, Styled};

    let (bg, border, icon, muted, text, caret_color): (Hsla, Hsla, Hsla, Hsla, Hsla, Hsla) = if dark
    {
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
        .child(
            svg()
                .data(NAV_SEARCH_FIELD_SVG)
                .size(px(18.))
                .text_color(icon),
        );

    match caret_utf16 {
        None => {
            let empty = value.is_empty();
            field = field
                .text_color(if empty { muted } else { text })
                .child(if empty { placeholder } else { value.into() });
        }
        Some(offset) => {
            let units: Vec<u16> = value.encode_utf16().collect();
            let at = offset.min(units.len());
            let before = String::from_utf16_lossy(&units[..at]);
            let after = String::from_utf16_lossy(&units[at..]);
            let composing = marked.unwrap_or("");
            let empty = before.is_empty() && after.is_empty() && composing.is_empty();
            let caret = if caret_visible {
                div().w(px(1.)).h(px(16.)).flex_none().bg(caret_color)
            } else {
                div().w(px(1.)).h(px(16.)).flex_none()
            };
            let composing_view = div()
                .flex_none()
                .text_color(caret_color)
                .underline()
                .child(composing.to_string());
            if empty {
                // Placeholder only: draw the caret at the very start as an
                // absolutely-positioned overlay so it does not consume layout
                // width and push the placeholder to the right.
                field = field
                    .text_color(text)
                    .child(
                        div()
                            .relative()
                            .min_w(px(0.))
                            .flex_1()
                            .truncate()
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.))
                                    .top(px(8.))
                                    .child(caret),
                            )
                            .child(
                                div()
                                    .text_color(muted)
                                    .child(placeholder),
                            ),
                    );
            } else {
                // Text before the caret takes its natural width so the caret
                // sits immediately after it; only trailing text flexes.
                field = field
                    .text_color(text)
                    .child(div().flex_none().child(before))
                    .child(composing_view)
                    .child(caret)
                    .child(div().min_w(px(0.)).flex_1().truncate().child(after));
            }
        }
    }
    field
}

/// Shape a single-line value with the window's current text style so that
/// hit-testing uses exactly the same font/size the field renders with. This
/// mirrors gpui-kit's `InputBase` which captures the real `LineLayout` during
/// paint and reuses it for pointer hit-testing.
pub fn shape_search_text(
    value: &str,
    window: &gpui::Window,
) -> gpui::ShapedLine {
    shape_search_text_colored(value, window, None)
}

/// Same as `shape_search_text` but with an explicit text color, used by the
/// self-painted view so placeholder and value can have different colors.
pub fn shape_search_text_colored(
    value: &str,
    window: &gpui::Window,
    color: Option<gpui::Hsla>,
) -> gpui::ShapedLine {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let mut run = style.to_run(value.len());
    if let Some(color) = color {
        run.color = color;
    }
    window.text_system().shape_line(
        value.into(),
        font_size,
        &[run],
        None,
    )
}

/// Map a pointer x (relative to the field's left edge) to a UTF-16 caret
/// offset using the captured layout. `text_origin_x` is the offset from the
/// field's left edge to the first glyph (padding + icon + gap).
pub fn search_caret_index_for_x(
    value: &str,
    layout: &gpui::ShapedLine,
    text_origin_x: f32,
    pointer_x: gpui::Pixels,
) -> usize {
    let local_x = pointer_x - gpui::px(text_origin_x);
    if local_x <= gpui::px(0.) || value.is_empty() {
        return 0;
    }
    // LineLayout indices are UTF-8 byte offsets; closest_index_for_x returns
    // the byte offset of the nearest glyph boundary.
    let byte_index = layout.closest_index_for_x(local_x).min(value.len());
    String::from_utf8_lossy(&value.as_bytes()[..byte_index])
        .encode_utf16()
        .count()
}

/// The x offset from the field's left edge to the first text glyph: 12pt
/// leading padding + 18pt search icon + 8pt gap, matching `search_field`.
pub const SEARCH_TEXT_ORIGIN_X: f32 = 12.0 + 18.0 + 8.0;

/// Shared capture of the search field's paint-time geometry. A canvas paint
/// closure only has `&mut App` and cannot mutate the view being rendered, so
/// the bounds/layout are written through this `Rc<RefCell<_>>` during paint
/// and read back from click/key handlers. This mirrors gpui-kit's `InputBase`,
/// which keeps `last_bounds`/`last_layout` on the state and uses them for
/// pointer hit-testing.
pub type SearchCapture = std::rc::Rc<std::cell::RefCell<Option<(
    gpui::Bounds<gpui::Pixels>,
    gpui::ShapedLine,
)>>>;

pub fn new_search_capture() -> SearchCapture {
    std::rc::Rc::new(std::cell::RefCell::new(None))
}

/// Editable search field with a self-painted text view. Text, placeholder and
/// caret are drawn from one layout (quiet-md style), so the caret never pushes
/// the placeholder and click hit-testing matches rendering exactly.
///
/// The returned element is the full field shell; the caller is responsible for
/// attaching focus/key/mouse handlers and for calling `window.handle_input`.
#[allow(clippy::too_many_arguments)]
pub fn editable_search_field(
    id: &'static str,
    placeholder: gpui::SharedString,
    value: &str,
    caret_utf16: usize,
    caret_visible: bool,
    focused: bool,
    dark: bool,
    capture: SearchCapture,
) -> gpui::Stateful<gpui::Div> {
    use gpui::{div, px, rgb, svg, Hsla, InteractiveElement, ParentElement, Styled};
    let (bg, border, icon, muted, text, caret_color): (Hsla, Hsla, Hsla, Hsla, Hsla, Hsla) = if dark
    {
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
    let _ = muted; // placeholder color is passed to the self-painted view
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
        .child(
            svg()
                .data(NAV_SEARCH_FIELD_SVG)
                .size(px(18.))
                .text_color(icon),
        )
        .child(
            div()
                .relative()
                .min_w(px(0.))
                .flex_1()
                .h(px(20.))
                .overflow_hidden()
                .text_size(px(14.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(search_text_canvas(
                    value.into(),
                    placeholder,
                    caret_utf16,
                    caret_visible,
                    focused,
                    text,
                    muted,
                    caret_color,
                    capture,
                )),
        )
}

/// Self-painted single-line text view for a search field. Text, placeholder
/// and caret are all drawn from one `LineLayout`, so the caret never shifts
/// the placeholder and click hit-testing uses exactly what was rendered —
/// the same approach as quiet-md's `RichTextElement`-backed `TextField`.
///
/// Returns an element that fills its parent. The captured layout is written
/// into `capture` during prepaint for pointer hit-testing.
#[allow(clippy::too_many_arguments)]
pub fn search_text_canvas(
    value: gpui::SharedString,
    placeholder: gpui::SharedString,
    caret_utf16: usize,
    caret_visible: bool,
    focused: bool,
    text_color: gpui::Hsla,
    placeholder_color: gpui::Hsla,
    caret_color: gpui::Hsla,
    capture: SearchCapture,
) -> gpui::AnyElement {
    use gpui::{canvas, fill, point, px, size, Bounds, IntoElement, Styled};
    let empty = value.is_empty();
    // The string actually drawn: placeholder when empty, value otherwise.
    let shown = if empty { placeholder.clone() } else { value.clone() };
    let shown_color = if empty { placeholder_color } else { text_color };
    let capture_prepaint = capture.clone();
    let caret_value = value.clone();
    canvas(
        move |bounds, window, _cx| {
            // Shape once with the real field style; cache for hit-testing.
            let shaped = shape_search_text_colored(&shown, window, Some(shown_color));
            *capture_prepaint.borrow_mut() = Some((bounds, shaped.clone()));
            shaped
        },
        move |bounds, shaped, window, cx| {
            // `ShapedLine::paint` places the baseline at origin.y + ascent for
            // a line of height ascent+descent. So pass origin.y such that the
            // glyph box is vertically centered in the field's 20pt row.
            let line_height = shaped.ascent + shaped.descent;
            let text_y = bounds.center().y - line_height / 2.0;
            let _ = shaped.paint(
                point(bounds.origin.x, text_y),
                line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
            if focused && caret_visible {
                // Caret at the glyph boundary for the UTF-16 caret offset.
                let byte_index = {
                    let units: Vec<u16> = caret_value.encode_utf16().collect();
                    let at = caret_utf16.min(units.len());
                    String::from_utf16_lossy(&units[..at]).len()
                };
                let caret_x = shaped.x_for_index(byte_index);
                let caret_h = (line_height - px(4.)).max(px(12.));
                let caret_y = text_y + (line_height - caret_h) / 2.0;
                let caret_bounds = Bounds::new(
                    point(bounds.origin.x + caret_x, caret_y),
                    size(px(1.), caret_h),
                );
                window.paint_quad(fill(caret_bounds, caret_color));
            }
        },
    )
    .size_full()
    .into_any_element()
}
