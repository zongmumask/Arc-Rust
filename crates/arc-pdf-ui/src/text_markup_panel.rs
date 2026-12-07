//! Floating markup panel anchored to a text selection.
//!
//! The panel is a plain GPUI entity in the window's own coordinate space.
//! `PdfView` publishes selection bounds, so scrolling and zooming need no
//! observer: the view recomputes the anchor from the same layout used for hit
//! testing (§1.2 anchored panel semantics without AppKit child controllers).

use crate::style::small_shadow;
use arc_pdf_core::{MarkupSubtype, TextSelection};
use gpui::prelude::*;
use gpui::*;

#[derive(Clone, Debug)]
pub struct MarkupRequested {
    pub subtype: MarkupSubtype,
    pub selection: TextSelection,
}

pub struct TextMarkupPanel {
    selection: Option<TextSelection>,
    bounds: Option<Bounds<Pixels>>,
}

impl TextMarkupPanel {
    pub fn new() -> Self {
        Self {
            selection: None,
            bounds: None,
        }
    }

    pub fn update_selection(
        &mut self,
        selection: Option<TextSelection>,
        bounds: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.selection = selection;
        self.bounds = bounds;
        cx.notify();
    }

    fn request(&self, subtype: MarkupSubtype, cx: &mut Context<Self>) {
        if let Some(selection) = self.selection.clone() {
            cx.emit(MarkupRequested { subtype, selection });
        }
    }
}

impl EventEmitter<MarkupRequested> for TextMarkupPanel {}

impl Render for TextMarkupPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(_selection), Some(bounds)) = (self.selection.clone(), self.bounds) else {
            return div().id("text-markup-panel-hidden").into_any_element();
        };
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
        let anchor_y = if bounds.origin.y + bounds.size.height + px(48.)
            < window.viewport_size().height
        {
            bounds.origin.y + bounds.size.height + px(6.)
        } else {
            bounds.origin.y - px(44.)
        };

        let button = |label: &'static str, subtype: MarkupSubtype| {
            div()
                .id(ElementId::Name(format!("markup-{label}").into()))
                .px(px(8.))
                .py(px(5.))
                .rounded_md()
                .cursor_pointer()
                .text_xs()
                .text_color(fg)
                .bg(bg)
                .hover(|style| style.bg(hsla(0.58, 0.95, 0.55, 0.18)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.request(subtype, cx)))
                .child(label)
                .into_any_element()
        };

        div()
            .id("text-markup-panel")
            .absolute()
            // Flip above the selection when there is not enough room below.
            .left(bounds.origin.x)
            .top(anchor_y)
            .flex()
            .flex_row()
            .gap(px(4.))
            .p(px(6.))
            .rounded_lg()
            .border_1()
            .border_color(border)
            .bg(bg)
            .shadow(small_shadow())
            .child(button("Highlight", MarkupSubtype::Highlight))
            .child(button("Underline", MarkupSubtype::Underline))
            .child(button("Strike", MarkupSubtype::Strikeout))
            .child(button("Squiggly", MarkupSubtype::Squiggly))
            .into_any_element()
    }
}
