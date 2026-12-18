//! Floating Fill & Sign toolbar, mirroring macOS `FillSignToolbarController`.
//!
//! Nine buttons in Swift order: Selection / Hand (a single group) followed by
//! Text / Date / Signature / Check / Cross / Stamp / Image. Selection is the
//! default and maps to `ToolKind::Read` so the existing form-field fill path
//! becomes reachable inside Fill & Sign mode, just like Swift's
//! `FillSignSelectionTool`.

use gpui::prelude::*;
use gpui::*;

use crate::tooltip::TipExt;

const SELECTION_SVG: &[u8] = include_bytes!("../../../assets/svg/cursor_arrow.svg");
const HAND_SVG: &[u8] = include_bytes!("../../../assets/svg/hand.svg");
const TEXT_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_text.svg");
const DATE_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_date.svg");
const SIGNATURE_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_signature.svg");
const CHECK_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_check.svg");
const CROSS_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_cross.svg");
const STAMP_SVG: &[u8] = include_bytes!("../../../assets/svg/fillsign_stamp.svg");
const IMAGE_SVG: &[u8] = include_bytes!("../../../assets/svg/image.svg");

const TOOLBAR_HEIGHT: Pixels = px(42.);
const TOOLBAR_TOP_MARGIN: Pixels = px(10.);
const TOOLBAR_SIDE_MARGIN: Pixels = px(2.);
const PILL_INSET: Pixels = px(4.);
const BUTTON_SIZE: Pixels = px(42.);
const WASH_SIZE: Pixels = px(30.);
const ICON_SIZE: Pixels = px(22.);
const CLEAR_BG: Hsla = hsla(0., 0., 0., 0.);
const HOVER_BG: Hsla = hsla(0., 0., 0.667, 0.2);

/// All buttons of the macOS FillSignToolbar, in Swift order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillSignTool {
    Selection,
    Hand,
    Text,
    Date,
    Signature,
    Check,
    Cross,
    Stamp,
    Image,
}

impl FillSignTool {
    const ALL: [Self; 9] = [
        Self::Selection,
        Self::Hand,
        Self::Text,
        Self::Date,
        Self::Signature,
        Self::Check,
        Self::Cross,
        Self::Stamp,
        Self::Image,
    ];

    fn icon(self) -> &'static [u8] {
        match self {
            Self::Selection => SELECTION_SVG,
            Self::Hand => HAND_SVG,
            Self::Text => TEXT_SVG,
            Self::Date => DATE_SVG,
            Self::Signature => SIGNATURE_SVG,
            Self::Check => CHECK_SVG,
            Self::Cross => CROSS_SVG,
            Self::Stamp => STAMP_SVG,
            Self::Image => IMAGE_SVG,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Selection => "Selection Tool",
            Self::Hand => "Hand Tool",
            Self::Text => "Text",
            Self::Date => "Date",
            Self::Signature => "Signature",
            Self::Check => "Check",
            Self::Cross => "Cross",
            Self::Stamp => "Stamp",
            Self::Image => "Image",
        }
    }

    /// Content types that have a creation popover on macOS. Reclicking them
    /// toggles that popover instead of switching back to the selection tool.
    fn has_creation_popover(self) -> bool {
        matches!(
            self,
            Self::Text | Self::Date | Self::Signature | Self::Stamp
        )
    }

    /// Content tools that own a core `FillSignEdit` type.
    pub fn core_tool(self) -> Option<arc_pdf_model::FillSignTool> {
        match self {
            Self::Text => Some(arc_pdf_model::FillSignTool::Text),
            Self::Date => Some(arc_pdf_model::FillSignTool::Date),
            Self::Signature => Some(arc_pdf_model::FillSignTool::Signature),
            Self::Check => Some(arc_pdf_model::FillSignTool::Check),
            Self::Cross => Some(arc_pdf_model::FillSignTool::Cross),
            Self::Stamp => Some(arc_pdf_model::FillSignTool::Stamp),
            Self::Image => Some(arc_pdf_model::FillSignTool::Image),
            Self::Selection | Self::Hand => None,
        }
    }

    pub fn view_tool(self) -> arc_pdf_canvas::ToolKind {
        match self {
            Self::Selection => arc_pdf_canvas::ToolKind::Read,
            Self::Hand => arc_pdf_canvas::ToolKind::Hand,
            Self::Text => arc_pdf_canvas::ToolKind::FillText,
            Self::Date => arc_pdf_canvas::ToolKind::FillDate,
            Self::Signature => arc_pdf_canvas::ToolKind::FillSignature,
            Self::Check => arc_pdf_canvas::ToolKind::FillCheck,
            Self::Cross => arc_pdf_canvas::ToolKind::FillCross,
            Self::Stamp => arc_pdf_canvas::ToolKind::FillStamp,
            Self::Image => arc_pdf_canvas::ToolKind::FillImage,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FillSignToolSelected(pub FillSignTool);

impl EventEmitter<FillSignToolSelected> for FillSignToolbar {}

pub struct FillSignToolbar {
    selected: FillSignTool,
}

impl Default for FillSignToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl FillSignToolbar {
    pub fn new() -> Self {
        Self {
            selected: FillSignTool::Selection,
        }
    }

    pub fn selected(&self) -> FillSignTool {
        self.selected
    }

    /// Entering the mode always resets to the selection tool, as Swift
    /// recreates `FillSignToolbarController` with Selection selected.
    pub fn reset_to_selection(&mut self) {
        self.selected = FillSignTool::Selection;
    }

    pub fn select(&mut self, tool: FillSignTool, cx: &mut Context<Self>) {
        // Swift `handleReclick`: the selection/hand group cycles; tools with
        // a creation popover keep their tool; the rest return to Selection.
        if self.selected == tool {
            self.selected = match tool {
                FillSignTool::Selection => FillSignTool::Hand,
                FillSignTool::Hand => FillSignTool::Selection,
                tool if !tool.has_creation_popover() => FillSignTool::Selection,
                _ => tool,
            };
        } else {
            self.selected = tool;
        }
        cx.emit(FillSignToolSelected(self.selected));
        cx.notify();
    }

    fn button(
        &self,
        tool: FillSignTool,
        icon_color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
            .tip(tool.tooltip(), None)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| this.select(tool, cx)))
            .child(
                div()
                    .id(ElementId::Name(
                        format!("fillsign-tool-{tool:?}-wash").into(),
                    ))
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
                    .children(
                        FillSignTool::ALL
                            .into_iter()
                            .map(|tool| self.button(tool, icon_color, cx)),
                    ),
            )
    }
}
