//! quiet.md-style tooltip: a solid, inverted bubble anchored below the
//! trigger, with a small arrow pointing at it.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    canvas, div, point, px, rgb, Bounds, Context, PathBuilder, Pixels, Point, Render, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window,
};
use crate::i18n::tr;

const GAP: f32 = 10.;
const ARROW: f32 = 5.;
const PAD_Y: f32 = 6.;
const PAD_X: f32 = 12.;
const LINE: f32 = 16.;

/// Tooltip view. `anchor` is the trigger's bounds; `origin` is where GPUI
/// placed the tooltip root (mouse + 1), used to convert absolute coords.
struct TipBubble {
    label: SharedString,
    anchor: Option<Bounds<Pixels>>,
    origin: Point<Pixels>,
}

impl Render for TipBubble {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let lines: Vec<SharedString> = self
            .label
            .split('\n')
            .map(|line| SharedString::from(line.to_string()))
            .collect();
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let bg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let fg = if dark { rgb(0x1D1D1F) } else { rgb(0xFFFFFF) };

        let bubble = div()
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .rounded(px(6.))
            .bg(bg)
            .text_color(fg)
            .text_size(px(12.))
            .line_height(px(LINE))
            .whitespace_nowrap()
            .flex()
            .flex_col()
            .children(lines.iter().map(|l| div().child(l.clone())));

        let Some(anchor) = self.anchor else {
            return div().pl(px(8.)).pt(px(10.)).child(bubble).into_any_element();
        };

        // Approximate the widest line (7px per ASCII char, 12 for CJK) so the
        // bubble can be centred on the trigger.
        let text_w = lines
            .iter()
            .map(|line| {
                px(line.chars().map(|c| if c.is_ascii() { 7. } else { 12. }).sum::<f32>())
            })
            .fold(px(0.), |a, b| a.max(b));
        let w = text_w + px(2. * PAD_X);
        let h = px(2. * PAD_Y + LINE * lines.len() as f32);
        let vp = window.viewport_size();

        let cx = anchor.center().x;
        let x = (cx - w / 2.).min(vp.width - w).max(px(0.));
        let fits_below = anchor.bottom() + px(GAP) + h <= vp.height;
        let y = if fits_below {
            anchor.bottom() + px(GAP)
        } else {
            (anchor.top() - px(GAP) - h).max(px(0.))
        };
        let tip_x = cx.max(x + px(10.)).min(x + w - px(10.));
        let below = fits_below;
        let (base, apex) = if below { (y, y - px(ARROW)) } else { (y + h, y + h + px(ARROW)) };

        let o = self.origin;
        let arrow = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let mut path = PathBuilder::fill();
                path.move_to(point(tip_x - px(ARROW), base));
                path.line_to(point(tip_x - px(0.8), apex + (base - apex) * 0.12));
                path.line_to(point(tip_x + px(0.8), apex + (base - apex) * 0.12));
                path.line_to(point(tip_x + px(ARROW), base));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, bg);
                }
            },
        )
        .absolute()
        .size(px(1.));

        div()
            .size(px(1.))
            .child(div().absolute().left(x - o.x).top(y - o.y).child(bubble))
            .child(arrow)
            .into_any_element()
    }
}

/// Format a tooltip like quiet-md: the label followed by the shortcut in the
/// language's own brackets (full-width in Chinese/Japanese, plain elsewhere).
pub fn tip_label(text: &'static str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(keys) => {
            let lang = crate::i18n::language();
            if lang.starts_with("zh") || lang.starts_with("ja") {
                format!("{text}（{keys}）")
            } else {
                format!("{text} ({keys})")
            }
        }
        None => tr(text).into_owned(),
    }
}

/// Attach a quiet.md-style tooltip to a button. The bubble appears below the
/// trigger with an arrow, and stays out of the way of a press.
pub fn tip(
    button: Stateful<gpui::Div>,
    label: impl Into<SharedString>,
) -> Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let record = bounds.clone();
    button
        // Zero-size canvas records the trigger's frame every layout pass.
        .child(
            canvas(
                move |b, _, _| record.set(Some(b)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset(px(0.)),
        )
        .tooltip_show_delay(std::time::Duration::ZERO)
        .tooltip(move |window, cx| {
            let origin = window.mouse_position() + point(px(1.), px(1.));
            cx.new(|_| TipBubble {
                label: label.clone(),
                anchor: bounds.get(),
                origin,
            })
            .into()
        })
}
