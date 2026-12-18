//! Floating Edit-mode toolbar: Select / Text / Image / Link.
//!
//! Swift `EditToolbarController` becomes `EditToolbar`: a GPUI `Entity`
//! already owns state and renders, so no Objective-C style Controller is
//! needed. Buttons emit `EditToolSelected`, handled by `PdfWindow`.

use gpui::prelude::*;
use gpui::*;

use crate::tooltip::TipExt;

const SELECT_SVG: &[u8] = include_bytes!("../../../assets/svg/cursor_arrow.svg");
const TEXT_SVG: &[u8] = include_bytes!("../../../assets/svg/text.svg");
const IMAGE_SVG: &[u8] = include_bytes!("../../../assets/svg/image.svg");
const LINK_SVG: &[u8] = include_bytes!("../../../assets/svg/link.svg");

const TOOLBAR_HEIGHT: Pixels = px(42.);
const TOOLBAR_TOP_MARGIN: Pixels = px(10.);
const TOOLBAR_SIDE_MARGIN: Pixels = px(2.);
const PILL_INSET: Pixels = px(4.);
const BUTTON_SIZE: Pixels = px(42.);
const WASH_SIZE: Pixels = px(30.);
const ICON_SIZE: Pixels = px(22.);
const CLEAR_BG: Hsla = hsla(0., 0., 0., 0.);
const HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTool {
    Select,
    Text,
    Image,
    Link,
}

impl EditTool {
    fn icon(self) -> &'static [u8] {
        match self {
            Self::Select => SELECT_SVG,
            Self::Text => TEXT_SVG,
            Self::Image => IMAGE_SVG,
            Self::Link => LINK_SVG,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Select => "Selection Tool",
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Link => "Link",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EditToolSelected(pub EditTool);

impl EventEmitter<EditToolSelected> for EditToolbar {}

pub struct EditToolbar {
    selected: EditTool,
}

impl Default for EditToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl EditToolbar {
    pub fn new() -> Self {
        Self {
            selected: EditTool::Select,
        }
    }

    pub fn selected(&self) -> EditTool {
        self.selected
    }

    /// Return the toolbar to Selection without emitting a tool switch, used
    /// when ESC or the Read tool leaves Edit mode.
    pub fn reset_to_select(&mut self, cx: &mut Context<Self>) {
        if self.selected != EditTool::Select {
            self.selected = EditTool::Select;
            cx.notify();
        }
    }

    pub fn select(&mut self, tool: EditTool, cx: &mut Context<Self>) {
        self.selected = tool;
        cx.emit(EditToolSelected(tool));
        cx.notify();
    }

    fn button(&self, tool: EditTool, icon_color: Hsla, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected == tool;
        let hover_group: SharedString = format!("edit-tool-{tool:?}").into();
        div()
            .group(hover_group.clone())
            .id(ElementId::Name(format!("edit-tool-{tool:?}").into()))
            .size(BUTTON_SIZE)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tip(tool.tooltip(), None)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| this.select(tool, cx)))
            .child(
                div()
                    .id(ElementId::Name(format!("edit-tool-{tool:?}-wash").into()))
                    .size(WASH_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(if selected { HOVER_BG } else { CLEAR_BG })
                    .group_hover(hover_group, |style| style.bg(HOVER_BG))
                    .child(
                        svg()
                            .data(tool.icon())
                            .size(ICON_SIZE)
                            .text_color(icon_color),
                    ),
            )
    }
}

impl Render for EditToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let pill_bg = if dark { rgb(0x323232) } else { rgb(0xEFEFEF) };
        let icon_color: Hsla = if dark {
            rgb(0xFFFFFF).into()
        } else {
            rgb(0x000000).into()
        };
        div()
            .id("edit-toolbar-overlay")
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
                    .id("edit-toolbar-pill")
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(PILL_INSET)
                    .rounded(px(10.))
                    .bg(pill_bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.button(EditTool::Select, icon_color, cx))
                    .child(self.button(EditTool::Text, icon_color, cx))
                    .child(self.button(EditTool::Image, icon_color, cx))
                    .child(self.button(EditTool::Link, icon_color, cx)),
            )
    }
}
