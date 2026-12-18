//! Floating markup panel anchored to a text selection.
//!
//! Mirrors Arc-macOS `TextMarkupToolbarView` + `BaseAnchoredPanelController`:
//! icon buttons, centred on the selected text, flipping above when needed.

use crate::style::small_shadow;
use arc_pdf_model::{MarkupSubtype, TextSelection};
use gpui::prelude::*;
use gpui::*;

const MARKUP_HIGHLIGHT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlight.svg");
const MARKUP_UNDERLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_underline.svg");
const MARKUP_SQUIGGLY_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_squiggly.svg");
const MARKUP_STRIKEOUT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_strikeout.svg");
const MARKUP_NOTE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const LOOKUP_SVG: &[u8] = include_bytes!("../../../assets/svg/lookup.svg");
const TRANSLATE_SVG: &[u8] = include_bytes!("../../../assets/svg/translate.svg");

const BUTTON_W: Pixels = px(32.);
const BUTTON_H: Pixels = px(40.);
const HOVER_SIZE: Pixels = px(30.); // 32 - 2*1 (contentInsets.left/right)
const ICON_SIZE: Pixels = px(20.);
const MARGIN: Pixels = px(7.);
/// macOS `TextMarkupToolbarView`: 7 buttons (32), divider (1) with 8pt
/// spacing each side, and 8pt edge insets.
const PANEL_WIDTH: Pixels = px(7. * 32. + 1. + 2. * 8. + 2. * 8.);

#[derive(Clone, Debug)]
pub struct MarkupRequested {
    pub subtype: MarkupSubtype,
    pub selection: TextSelection,
}

#[derive(Clone, Debug)]
pub struct LookupRequested {
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct TranslateRequested {
    pub text: String,
}

pub struct TextMarkupPanel {
    selection: Option<TextSelection>,
    bounds: Option<Bounds<Pixels>>,
    /// Only show after the selection gesture completes (mouse up / double click).
    committed: bool,
}

impl TextMarkupPanel {
    pub fn new() -> Self {
        Self {
            selection: None,
            bounds: None,
            committed: false,
        }
    }

    /// Update the anchor as the selection changes, but keep the panel hidden
    /// until `commit` is called on mouse up.
    pub fn update_selection(
        &mut self,
        selection: Option<TextSelection>,
        bounds: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.selection = selection;
        self.bounds = bounds;
        if !self.committed {
            cx.notify();
        }
    }

    pub fn commit(&mut self, cx: &mut Context<Self>) {
        self.committed = true;
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.committed = false;
        self.selection = None;
        self.bounds = None;
        cx.notify();
    }

    fn request(&self, subtype: MarkupSubtype, cx: &mut Context<Self>) {
        if let Some(selection) = self.selection.clone() {
            cx.emit(MarkupRequested { subtype, selection });
        }
    }

    fn lookup(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection.as_ref().map(|s| s.text.clone()) {
            cx.emit(LookupRequested { text });
        }
    }

    fn translate(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection.as_ref().map(|s| s.text.clone()) {
            cx.emit(TranslateRequested { text });
        }
    }
}

impl EventEmitter<MarkupRequested> for TextMarkupPanel {}
impl EventEmitter<LookupRequested> for TextMarkupPanel {}
impl EventEmitter<TranslateRequested> for TextMarkupPanel {}

impl Render for TextMarkupPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(_selection), Some(bounds)) = (self.selection.clone(), self.bounds) else {
            return div().id("text-markup-panel-hidden").into_any_element();
        };
        if !self.committed {
            return div().id("text-markup-panel-pending").into_any_element();
        }
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let bg = if dark {
            hsla(0.0, 0.0, 0.14, 0.98)
        } else {
            hsla(0.0, 0.0, 1.0, 0.98)
        };
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let border = if dark {
            hsla(0.0, 0.0, 1.0, 0.14)
        } else {
            hsla(0.0, 0.0, 0.0, 0.12)
        };
        let icon_color = fg;

        // Horizontal: centre on the selected rect, clamped inside the window.
        let vp = window.viewport_size();
        let center_x = bounds.origin.x + bounds.size.width / 2.;
        let left = (center_x - PANEL_WIDTH / 2.)
            .max(MARGIN)
            .min(vp.width - PANEL_WIDTH - MARGIN);

        // Vertical: below the selection unless there isn't room (then above).
        let panel_h = BUTTON_H;
        let place_above = bounds.origin.y + bounds.size.height + MARGIN + panel_h
            > vp.height - px(52.);
        let top = if place_above {
            bounds.origin.y - panel_h - MARGIN
        } else {
            bounds.origin.y + bounds.size.height + MARGIN
        };

        let icon_button = |id: &'static str, data: &'static [u8]| {
            let hover_group: SharedString = format!("markup-hover-{id}").into();
            let group_name = hover_group.clone();
            div()
                .id(ElementId::Name(id.into()))
                .group(hover_group)
                .relative()
                .w(BUTTON_W)
                .h(BUTTON_H)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // macOS hover background: bounds inset by (1, 5) -> 30x30
                // square, rounded 6, filled with the hover colour.
                .child(
                    div()
                        .absolute()
                        .left(px(1.))
                        .top(px(5.))
                        .size(HOVER_SIZE)
                        .rounded(px(6.))
                        .group_hover(group_name, |style| {
                            style.bg(hsla(0.58, 0.95, 0.55, 0.18))
                        }),
                )
                .child(svg().data(data).size(ICON_SIZE).text_color(icon_color))
        };

        div()
            .id("text-markup-panel")
            .absolute()
            .left(left)
            .top(top)
            .w(PANEL_WIDTH)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .rounded_lg()
            .border_1()
            .border_color(border)
            .bg(bg)
            .shadow(small_shadow())
            .child(
                icon_button("markup-highlight", MARKUP_HIGHLIGHT_SVG)
                    .on_click(cx.listener(|this, _, _, cx| this.request(MarkupSubtype::Highlight, cx))),
            )
            .child(
                icon_button("markup-underline", MARKUP_UNDERLINE_SVG)
                    .on_click(cx.listener(|this, _, _, cx| this.request(MarkupSubtype::Underline, cx))),
            )
            .child(
                icon_button("markup-squiggly", MARKUP_SQUIGGLY_SVG)
                    .on_click(cx.listener(|this, _, _, cx| this.request(MarkupSubtype::Squiggly, cx))),
            )
            .child(
                icon_button("markup-strikeout", MARKUP_STRIKEOUT_SVG)
                    .on_click(cx.listener(|this, _, _, cx| this.request(MarkupSubtype::Strikeout, cx))),
            )
            .child(
                icon_button("markup-note", MARKUP_NOTE_SVG)
                    .on_click(cx.listener(|_, _, _, _| {})),
            )
            // Divider between markup tools and lookup/translate.
            .child(div().w(px(1.)).h(px(12.)).mx(px(8.)).bg(border))
            .child(
                icon_button("markup-lookup", LOOKUP_SVG)
                    .on_click(cx.listener(|this, _, _, cx| this.lookup(cx))),
            )
            .child(
                icon_button("markup-translate", TRANSLATE_SVG)
                    .on_click(cx.listener(|this, _, _, cx| this.translate(cx))),
            )
            .into_any_element()
    }
}
