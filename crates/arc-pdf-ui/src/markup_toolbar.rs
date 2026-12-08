//! Markup work-mode toolbar, ported from macOS `MarkupToolbarController`.
//!
//! Rust naming: the Objective-C `MarkupToolbarController` becomes `MarkupToolbar`.
//! A GPUI `Entity` already owns state and renders itself, so no Controller layer
//! is needed. Buttons emit `MarkupToolSelected`, which `PdfWindow` turns into a
//! `markup_style` and a view tool switch.
//!
//! Geometry, grouping, icons and colors follow Quill's Swift implementation:
//! a 42pt floating strip, 10pt below the top of the PDF area, with a centered
//! `tertiaryColor` pill (radius 10) holding icon buttons and three groups.

use arc_pdf_core::{MarkupStyle, MarkupSubtype};
use crate::style::small_shadow;
use gpui::prelude::*;
use gpui::*;
use std::time::Duration;

const SELECT_SVG: &[u8] = include_bytes!("../../../assets/svg/cursor_arrow.svg");
const HAND_SVG: &[u8] = include_bytes!("../../../assets/svg/hand.svg");
const HIGHLIGHT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlight.svg");
const STRIKEOUT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_strikeout.svg");
const UNDERLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_underline.svg");
const SQUIGGLY_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_squiggly.svg");
const NOTE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const PEN_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_pen.svg");
const HIGHLIGHTER_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlighter.svg");
const RECTANGLE_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_rectangle.svg");
const CIRCLE_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_circle.svg");
const LINE_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_line.svg");
const ARROW_SVG: &[u8] = include_bytes!("../../../assets/svg/shape_arrow.svg");
const ERASER_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_eraser.svg");
const EMOJI_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_emoji.svg");
const CHEVRON_DOWN_SVG: &[u8] = include_bytes!("../../../assets/svg/chevron_down.svg");
const MORE_SVG: &[u8] = include_bytes!("../../../assets/svg/chevron_forward_2.svg");

const TOOLBAR_HEIGHT: Pixels = px(42.);
const TOOLBAR_TOP_MARGIN: Pixels = px(10.);
const TOOLBAR_SIDE_MARGIN: Pixels = px(2.);
const TOOLBAR_MIN_SIDE_MARGIN: Pixels = px(12.);
const STACK_GAP: f32 = 4.;
const PILL_INSET: Pixels = px(4.);
const BUTTON_SIZE: Pixels = px(42.);
/// `toolbarContentInsets` (6,6,6,6): the hover/selected wash is inset from
/// the button bounds, so it never touches the toolbar pill.
const BUTTON_WASH_SIZE: Pixels = px(30.);
/// `toolButtonGroupInsets` is NSEdgeInsets(top: 8, left: 3, bottom: 8, right: 3).
const GROUP_WASH_SIZE: Pixels = px(28.);
const GROUP_MAIN_WIDTH: Pixels = px(34.);
const GROUP_ARROW_WIDTH: Pixels = px(10.);
const GROUP_HEIGHT: Pixels = px(44.);
const ARROW_HEIGHT: Pixels = px(26.);
const ICON_SIZE: Pixels = px(22.);
const CLEAR_BG: Hsla = hsla(0., 0., 0., 0.);
/// `NSColor.lightGray.withAlphaComponent(0.2)` in Quill.
const HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

/// One toolbar item. The order mirrors `MarkupToolbarController.setupViews`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupTool {
    Select,
    Hand,
    Highlight,
    Strikeout,
    Underline,
    Squiggly,
    StickyNote,
    Pen,
    Highlighter,
    Rectangle,
    Circle,
    Line,
    Arrow,
    Eraser,
    Emoji,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolGroup {
    Selection,
    TextMarkup,
    Shape,
    More,
}

impl MarkupTool {
    /// Tooltip is also the semantic key in Swift (`markupSubtype(for:)`).
    fn tooltip(self) -> &'static str {
        match self {
            Self::Select => "Selection Tool",
            Self::Hand => "Hand Tool",
            Self::Highlight => "Highlight",
            Self::Strikeout => "Strikethrough",
            Self::Underline => "Underline",
            Self::Squiggly => "Squiggly",
            Self::StickyNote => "Sticky Note",
            Self::Pen => "Pen",
            Self::Highlighter => "Highlighter",
            Self::Rectangle => "Rectangle",
            Self::Circle => "Circle",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Eraser => "Eraser",
            Self::Emoji => "Stickers",
        }
    }

    fn icon(self) -> &'static [u8] {
        match self {
            Self::Select => SELECT_SVG,
            Self::Hand => HAND_SVG,
            Self::Highlight => HIGHLIGHT_SVG,
            Self::Strikeout => STRIKEOUT_SVG,
            Self::Underline => UNDERLINE_SVG,
            Self::Squiggly => SQUIGGLY_SVG,
            Self::StickyNote => NOTE_SVG,
            Self::Pen => PEN_SVG,
            Self::Highlighter => HIGHLIGHTER_SVG,
            Self::Rectangle => RECTANGLE_SVG,
            Self::Circle => CIRCLE_SVG,
            Self::Line => LINE_SVG,
            Self::Arrow => ARROW_SVG,
            Self::Eraser => ERASER_SVG,
            Self::Emoji => EMOJI_SVG,
        }
    }

    fn group(self) -> Option<ToolGroup> {
        match self {
            Self::Select | Self::Hand => Some(ToolGroup::Selection),
            Self::Highlight | Self::Strikeout | Self::Underline | Self::Squiggly => {
                Some(ToolGroup::TextMarkup)
            }
            Self::Rectangle | Self::Circle | Self::Line | Self::Arrow => Some(ToolGroup::Shape),
            _ => None,
        }
    }

    /// The four text-markup buttons map to a `MarkupSubtype`, mirroring Swift
    /// `markupSubtype(for:)`.
    pub fn subtype(self) -> Option<MarkupSubtype> {
        match self {
            Self::Highlight => Some(MarkupSubtype::Highlight),
            Self::Strikeout => Some(MarkupSubtype::Strikeout),
            Self::Underline => Some(MarkupSubtype::Underline),
            Self::Squiggly => Some(MarkupSubtype::Squiggly),
            _ => None,
        }
    }
}

impl ToolGroup {
    fn items(self) -> &'static [MarkupTool] {
        match self {
            Self::Selection => &[MarkupTool::Select, MarkupTool::Hand],
            Self::TextMarkup => &[
                MarkupTool::Highlight,
                MarkupTool::Strikeout,
                MarkupTool::Underline,
                MarkupTool::Squiggly,
            ],
            Self::Shape => &[
                MarkupTool::Rectangle,
                MarkupTool::Circle,
                MarkupTool::Line,
                MarkupTool::Arrow,
            ],
            Self::More => &[MarkupTool::Eraser, MarkupTool::Emoji],
        }
    }
}

/// Emitted when a toolbar button is clicked.
#[derive(Clone, Copy, Debug)]
pub struct MarkupToolSelected(pub MarkupTool);

/// Emitted when a sticker glyph is chosen from the emoji palette.
#[derive(Clone, Debug)]
pub struct MarkupStampSelected(pub String);

struct ToolbarTooltip {
    label: SharedString,
}

impl Render for ToolbarTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(0x2C2C2E))
            .text_size(px(12.))
            .text_color(rgb(0xFFFFFF))
            .child(self.label.clone())
    }
}

/// State + view for the markup toolbar. Mirrors Swift's selected-button
/// exclusivity, group variants, responsive collapse and default color.
pub struct MarkupToolbar {
    selected: MarkupTool,
    selection_tool: MarkupTool,
    text_tool: MarkupTool,
    shape_tool: MarkupTool,
    style: MarkupStyle,
    open_menu: Option<ToolGroup>,
    open_emoji: bool,
    available_width: Pixels,
    /// Eraser and emoji collapse into a More menu when the PDF area is narrow.
    visible_collapsible: usize,
}

impl MarkupToolbar {
    pub fn new() -> Self {
        Self {
            selected: MarkupTool::Select,
            selection_tool: MarkupTool::Select,
            text_tool: MarkupTool::Highlight,
            shape_tool: MarkupTool::Rectangle,
            style: MarkupStyle::default(),
            open_menu: None,
            open_emoji: false,
            available_width: px(1200.),
            visible_collapsible: 2,
        }
    }

    pub fn style(&self) -> MarkupStyle {
        self.style
    }

    pub fn selected(&self) -> MarkupTool {
        self.selected
    }

    /// Programmatic selection (e.g. from the Annotate menu), keeping the same
    /// exclusivity as a toolbar click.
    pub fn select(&mut self, tool: MarkupTool, cx: &mut Context<Self>) {
        self.selected = tool;
        match tool.group() {
            Some(ToolGroup::Selection) => self.selection_tool = tool,
            Some(ToolGroup::TextMarkup) => self.text_tool = tool,
            Some(ToolGroup::Shape) => self.shape_tool = tool,
            Some(ToolGroup::More) | None => {}
        }
        if let Some(subtype) = tool.subtype() {
            self.style.subtype = subtype;
        }
        self.open_menu = None;
        self.open_emoji = false;
        cx.emit(MarkupToolSelected(tool));
        cx.notify();
    }

    /// Called with the width of the PDF area; no `notify` so this can run
    /// inside `PdfWindow::render`.
    pub fn set_available_width(&mut self, width: Pixels) {
        self.available_width = width;
        let available = (width - TOOLBAR_MIN_SIDE_MARGIN * 2.).max(px(0.));
        let mut count = 2;
        while count > 0 && self.required_width(count) > available {
            count -= 1;
        }
        while count < 2 && self.required_width(count + 1) <= available {
            count += 1;
        }
        self.visible_collapsible = count;
    }

    /// Mirrors `BaseToolbarController.requiredWidth()`.
    fn required_width(&self, collapsible: usize) -> Pixels {
        let fixed = px(44.) * 3. + px(42.) * 3.;
        let collapsible_width = px(42. * collapsible as f32);
        let more = if collapsible < 2 { px(28.) } else { px(0.) };
        let items = 6 + collapsible + usize::from(collapsible < 2);
        fixed
            + collapsible_width
            + more
            + px(STACK_GAP * items.saturating_sub(1) as f32)
            + px(STACK_GAP * 2.)
    }

    fn toggle_menu(&mut self, group: ToolGroup, cx: &mut Context<Self>) {
        self.open_menu = if self.open_menu == Some(group) {
            None
        } else {
            Some(group)
        };
        self.open_emoji = false;
        cx.notify();
    }

    fn toggle_emoji(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.open_emoji = !self.open_emoji;
        cx.notify();
    }

    fn tooltip_element(tool: MarkupTool) -> impl Fn(&mut Window, &mut App) -> AnyView {
        move |_, cx| {
            let label = SharedString::from(tool.tooltip());
            cx.new(|_| ToolbarTooltip { label }).into()
        }
    }

    fn icon_button(
        &self,
        tool: MarkupTool,
        icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected == tool;
        let hover_group: SharedString = format!("markup-tool-{tool:?}").into();
        div()
            .group(hover_group.clone())
            .id(ElementId::Name(format!("markup-tool-{tool:?}").into()))
            .size(BUTTON_SIZE)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip_show_delay(Duration::ZERO)
            .tooltip(Self::tooltip_element(tool))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if tool == MarkupTool::Emoji {
                    this.toggle_emoji(cx);
                } else {
                    this.select(tool, cx);
                }
            }))
            .child(
                div()
                    .id(ElementId::Name(format!("markup-tool-{tool:?}-wash").into()))
                    .size(BUTTON_WASH_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(if selected { HOVER_BG } else { CLEAR_BG })
                    .group_hover(hover_group, |style| style.bg(HOVER_BG))
                    .child(svg().data(tool.icon()).size(ICON_SIZE).text_color(icon_color)),
            )
    }

    fn group_button(
        &self,
        group: ToolGroup,
        current: MarkupTool,
        icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected == current;
        let menu_open = self.open_menu == Some(group);
        let main_id = ElementId::Name(format!("markup-group-{group:?}-main").into());
        let arrow_id = ElementId::Name(format!("markup-group-{group:?}-arrow").into());
        let group_id = ElementId::Name(format!("markup-group-{group:?}").into());
        let main_hover: SharedString = format!("markup-group-{group:?}-main").into();

        div()
            .id(group_id)
            .relative()
            .flex()
            .flex_row()
            .items_center()
            .child(
                div()
                    .group(main_hover.clone())
                    .id(main_id)
                    .w(GROUP_MAIN_WIDTH)
                    .h(GROUP_HEIGHT)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tooltip_show_delay(Duration::ZERO)
                    .tooltip(Self::tooltip_element(current))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.select(current, cx)))
                    .child(
                        div()
                            .id(ElementId::Name(
                                format!("markup-group-{group:?}-wash").into(),
                            ))
                            .size(GROUP_WASH_SIZE)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(if selected { HOVER_BG } else { CLEAR_BG })
                            .group_hover(main_hover, |style| style.bg(HOVER_BG))
                            .child(
                                svg()
                                    .data(current.icon())
                                    .size(ICON_SIZE)
                                    .text_color(icon_color),
                            ),
                    ),
            )
            .child(
                div()
                    .id(arrow_id)
                    .w(GROUP_ARROW_WIDTH)
                    .h(ARROW_HEIGHT)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .bg(if menu_open { HOVER_BG } else { CLEAR_BG })
                    .hover(|style| style.bg(HOVER_BG))
                    .cursor_pointer()
                    .tooltip_show_delay(Duration::ZERO)
                    .tooltip(move |_, cx| {
                        let label = SharedString::from("Expand");
                        cx.new(|_| ToolbarTooltip { label }).into()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(group, cx)))
                    .child(
                        svg()
                            .data(CHEVRON_DOWN_SVG)
                            .w(px(8.))
                            .h(px(4.))
                            .text_color(icon_color),
                    ),
            )
            .when(menu_open, |d| d.child(self.group_menu(group, icon_color, cx, px(46.))))
    }

    /// `NSMenu` equivalent: icon + title + checkmark. macOS pops this above
    /// the group in a separate window; GPUI keeps it inside the app window and
    /// places it just below the pill with `toolbarMenuVerticalSpacing` (2pt).
    fn group_menu(
        &self,
        group: ToolGroup,
        icon_color: Hsla,
        cx: &mut Context<Self>,
        offset: Pixels,
    ) -> impl IntoElement {
        let dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let menu_id = ElementId::Name(format!("markup-menu-{group:?}").into());
        div()
            .id(menu_id)
            .absolute()
            .top(offset)
            .left(px(0.))
            .min_w(px(160.))
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(px(6.))
            .bg(if dark { rgb(0x2C2C2E) } else { rgb(0xFFFFFF) })
            .border_1()
            .border_color(if dark { rgb(0x3B3B3D) } else { rgb(0xD6D6D8) })
            .shadow(small_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this: &mut Self, _, _, cx| {
                this.open_menu = None;
                cx.notify();
            }))
            .children(group.items().iter().copied().map(|tool| {
                let item_id = ElementId::Name(format!("markup-menu-item-{tool:?}").into());
                div()
                    .id(item_id)
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(hsla(0., 0., 0., 0.06)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.select(tool, cx)))
                    .child(svg().data(tool.icon()).size(px(16.)).text_color(icon_color))
                    .child(tool.tooltip())
                    .child(div().flex_1())
                    .when(self.selected == tool, |d| d.child("✓"))
            }))
    }

    fn emoji_palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        const EMOJI: &[&str] = &["⭐", "❤️", "👍", "🔥", "🎉", "✅", "💡", "😀"];
        div()
            .id("markup-emoji-palette")
            .absolute()
            .top(px(46.))
            .right(px(0.))
            .w(px(176.))
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(4.))
            .p(px(6.))
            .rounded(px(8.))
            .bg(if matches!(
                cx.window_appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ) {
                rgb(0x2C2C2E)
            } else {
                rgb(0xFFFFFF)
            })
            .border_1()
            .border_color(rgb(0x44_888888))
            .shadow(small_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this: &mut Self, _, _, cx| {
                this.open_emoji = false;
                cx.notify();
            }))
            .children(EMOJI.iter().copied().enumerate().map(|(index, glyph)| {
                let id = ElementId::Name(format!("markup-emoji-{index}").into());
                let value = glyph.to_string();
                div()
                    .id(id)
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(hsla(0., 0., 0., 0.08)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(MarkupTool::Emoji, cx);
                        cx.emit(MarkupStampSelected(value.clone()));
                    }))
                    .child(glyph)
            }))
    }

    fn more_button(&self, icon_color: Hsla, cx: &mut Context<Self>) -> impl IntoElement {
        let menu_open = self.open_menu == Some(ToolGroup::More);
        div()
            .id("markup-toolbar-more")
            .relative()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|style| style.bg(HOVER_BG))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                this.toggle_menu(ToolGroup::More, cx);
            }))
            .child(svg().data(MORE_SVG).size(px(13.)).text_color(icon_color))
            .when(menu_open, |d| {
                d.child(self.group_menu(ToolGroup::More, icon_color, cx, px(30.)))
            })
    }
}

impl EventEmitter<MarkupToolSelected> for MarkupToolbar {}
impl EventEmitter<MarkupStampSelected> for MarkupToolbar {}

impl Render for MarkupToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        // ThemeColor.tertiaryColor: 0xEFEFEF (light) / 0x323232 (dark).
        let pill_bg = if dark { rgb(0x323232) } else { rgb(0xEFEFEF) };
        let icon_color: Hsla = if dark {
            rgb(0xFFFFFF).into()
        } else {
            rgb(0x000000).into()
        };
        let collapsible = self.visible_collapsible;

        div()
            .id("markup-toolbar-overlay")
            .absolute()
            .top(TOOLBAR_TOP_MARGIN)
            .left(TOOLBAR_SIDE_MARGIN)
            .right(TOOLBAR_SIDE_MARGIN)
            .h(TOOLBAR_HEIGHT)
            .flex()
            .flex_row()
            .justify_center()
            .items_center()
            .child(
                div()
                    .id("markup-toolbar-pill")
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(PILL_INSET)
                    .rounded(px(10.))
                    .bg(pill_bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.group_button(
                        ToolGroup::Selection,
                        self.selection_tool,
                        icon_color,
                        cx,
                    ))
                    .child(self.group_button(
                        ToolGroup::TextMarkup,
                        self.text_tool,
                        icon_color,
                        cx,
                    ))
                    .child(self.icon_button(MarkupTool::StickyNote, icon_color, cx))
                    .child(self.icon_button(MarkupTool::Pen, icon_color, cx))
                    .child(self.icon_button(MarkupTool::Highlighter, icon_color, cx))
                    .child(self.group_button(
                        ToolGroup::Shape,
                        self.shape_tool,
                        icon_color,
                        cx,
                    ))
                    .when(collapsible > 0, |d| {
                        d.child(self.icon_button(MarkupTool::Eraser, icon_color, cx))
                    })
                    .when(collapsible > 1, |d| {
                        d.child(self.icon_button(MarkupTool::Emoji, icon_color, cx))
                    })
                    .when(collapsible < 2, |d| d.child(self.more_button(icon_color, cx)))
                    .when(self.open_emoji, |d| d.child(self.emoji_palette(cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{MarkupSubtype, MarkupTool};

    #[test]
    fn text_markup_buttons_map_to_subtypes() {
        assert!(matches!(
            MarkupTool::Highlight.subtype(),
            Some(MarkupSubtype::Highlight)
        ));
        assert!(matches!(
            MarkupTool::Strikeout.subtype(),
            Some(MarkupSubtype::Strikeout)
        ));
        assert!(matches!(
            MarkupTool::Underline.subtype(),
            Some(MarkupSubtype::Underline)
        ));
        assert!(matches!(
            MarkupTool::Squiggly.subtype(),
            Some(MarkupSubtype::Squiggly)
        ));
        assert!(MarkupTool::StickyNote.subtype().is_none());
        assert!(MarkupTool::Select.subtype().is_none());
    }
}
