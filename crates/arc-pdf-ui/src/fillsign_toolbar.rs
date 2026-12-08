//! Floating Fill & Sign toolbar: Text / Signature / Date / Check / Cross / Stamp.
//!
//! Mirrors the six Arc macOS FillSignCreateTool buttons and uses the matching
//! icon assets. Selecting a tool emits `FillSignToolSelected` for `PdfWindow`.

use gpui::prelude::*;
use gpui::*;
use std::time::Duration;

const TEXT_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_text.svg");
const SIGNATURE_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_signature.svg");
const DATE_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_date.svg");
const CHECK_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_check.svg");
const CROSS_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_cross.svg");
const STAMP_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_stamp.svg");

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
pub enum FillSignTool {
    Text,
    Signature,
    Date,
    Check,
    Cross,
    Stamp,
}

impl FillSignTool {
    fn icon(self) -> &'static [u8] {
        match self {
            Self::Text => TEXT_SVG,
            Self::Signature => SIGNATURE_SVG,
            Self::Date => DATE_SVG,
            Self::Check => CHECK_SVG,
            Self::Cross => CROSS_SVG,
            Self::Stamp => STAMP_SVG,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Signature => "Signature",
            Self::Date => "Date",
            Self::Check => "Checkmark",
            Self::Cross => "Cross",
            Self::Stamp => "Stamp",
        }
    }

    pub fn core_tool(self) -> arc_pdf_core::FillSignTool {
        match self {
            Self::Text => arc_pdf_core::FillSignTool::Text,
            Self::Signature => arc_pdf_core::FillSignTool::Signature,
            Self::Date => arc_pdf_core::FillSignTool::Date,
            Self::Check => arc_pdf_core::FillSignTool::Check,
            Self::Cross => arc_pdf_core::FillSignTool::Cross,
            Self::Stamp => arc_pdf_core::FillSignTool::Stamp,
        }
    }

    pub fn view_tool(self) -> arc_pdf_view::ToolKind {
        match self {
            Self::Text => arc_pdf_view::ToolKind::FillText,
            Self::Signature => arc_pdf_view::ToolKind::FillSignature,
            Self::Date => arc_pdf_view::ToolKind::FillDate,
            Self::Check => arc_pdf_view::ToolKind::FillCheck,
            Self::Cross => arc_pdf_view::ToolKind::FillCross,
            Self::Stamp => arc_pdf_view::ToolKind::FillStamp,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FillSignToolSelected(pub FillSignTool);

impl EventEmitter<FillSignToolSelected> for FillSignToolbar {}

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
            .text_color(rgb(0xFFFFFF))
            .text_size(px(12.))
            .child(self.label.clone())
    }
}

pub struct FillSignToolbar {
    selected: FillSignTool,
}

impl FillSignToolbar {
    pub fn new() -> Self {
        Self {
            selected: FillSignTool::Text,
        }
    }

    pub fn selected(&self) -> FillSignTool {
        self.selected
    }

    pub fn select(&mut self, tool: FillSignTool, cx: &mut Context<Self>) {
        self.selected = tool;
        cx.emit(FillSignToolSelected(tool));
        cx.notify();
    }

    fn button(&self, tool: FillSignTool, icon_color: Hsla, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected == tool;
        let hover_group: SharedString = format!("fillsign-tool-{tool:?}").into();
        div()
            .group(hover_group.clone())
            .id(ElementId::Name(format!("fillsign-tool-{tool:?}").into()))
            .size(BUTTON_SIZE)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip_show_delay(Duration::ZERO)
            .tooltip(move |_, cx| {
                let label = SharedString::from(tool.tooltip());
                cx.new(|_| ToolbarTooltip { label }).into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| this.select(tool, cx)))
            .child(
                div()
                    .id(ElementId::Name(format!("fillsign-tool-{tool:?}-wash").into()))
                    .size(WASH_SIZE)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(if selected { HOVER_BG } else { CLEAR_BG })
                    .group_hover(hover_group, |style| style.bg(HOVER_BG))
                    .child(svg().data(tool.icon()).size(ICON_SIZE).text_color(icon_color)),
            )
    }
}

impl Render for FillSignToolbar {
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
            .id("fillsign-toolbar-overlay")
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
                    .id("fillsign-toolbar-pill")
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px(PILL_INSET)
                    .rounded(px(10.))
                    .bg(pill_bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.button(FillSignTool::Text, icon_color, cx))
                    .child(self.button(FillSignTool::Signature, icon_color, cx))
                    .child(self.button(FillSignTool::Date, icon_color, cx))
                    .child(self.button(FillSignTool::Check, icon_color, cx))
                    .child(self.button(FillSignTool::Cross, icon_color, cx))
                    .child(self.button(FillSignTool::Stamp, icon_color, cx)),
            )
    }
}
