//! Shared tooltip component (crate-agnostic; no i18n here): a standalone `Tooltip` view, the `TipExt`
//! extension trait, and a dynamic ellipsis variant. Ported from quiet-md's
//! `ui.rs` so any element can attach a tooltip by chaining `.tip(...)`.
//!
//! The bubble is anchored on the trigger's bounds rather than on the mouse:
//! a zero-size canvas records those bounds each layout pass, the bubble is
//! centred on the trigger's x, and an arrow points back at it. The preferred
//! side flips when there is no room in the window.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    canvas, div, point, px, rgb, Bounds, Context, Div, Hsla, IndentAdjustment, LineFragment,
    PathBuilder, Pixels, Point, Render, SharedString, Stateful, TextRun, Window, WindowAppearance,
};

/// Radix's offset between the trigger and the bubble.
const TIP_GAP: f32 = 10.;
/// Half-width of the arrow; the triangle sticks out this far from the bubble.
const TIP_ARROW: f32 = 5.;
const TIP_PAD_X: f32 = 12.;
const TIP_PAD_Y: f32 = 6.;
const TIP_RADIUS: f32 = 6.;
const TIP_LINE: f32 = 16.;
const TIP_FONT_SIZE: f32 = 12.;
const CUT_TIP_W: f32 = 320.;
const CUT_TIP_LINES: usize = 12;

thread_local! {
    /// Trigger suppressed by a press, until the pointer leaves its bounds.
    /// Keeps a tooltip from covering the menu that the same press opened.
    static TIP_PRESSED: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

/// Preferred side of the trigger. Flipped when it does not fit.
#[derive(Clone, Copy, PartialEq)]
pub enum TipSide {
    /// Window chrome: below the trigger.
    Below,
    /// Document controls: above the trigger.
    Above,
    /// Menu rows: to the right of the trigger.
    Right,
}

/// The tooltip bubble. Created by [`TipExt::tip_label`] and friends.
pub struct Tooltip {
    label: SharedString,
    anchor: Option<Bounds<Pixels>>,
    /// Where GPUI placed the tooltip root (mouse + 1 at show time).
    origin: Point<Pixels>,
    side: TipSide,
}

/// Inverted bubble: dark ink in light mode, light ink in dark mode. This is
/// the project's equivalent of quiet-md's `foreground`/`background` tokens.
fn tip_bg(window: &Window) -> Hsla {
    if matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    ) {
        rgb(0xE7E7E7).into()
    } else {
        rgb(0x1D1D1F).into()
    }
}

fn tip_fg(window: &Window) -> Hsla {
    if matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    ) {
        rgb(0x1D1D1F).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.label.is_empty()
            || (self.anchor.is_some() && TIP_PRESSED.get() == self.anchor)
        {
            return div().into_any_element();
        }
        let lines: Vec<SharedString> = self
            .label
            .split('\n')
            .map(|line| SharedString::from(line.to_string()))
            .collect();
        let bubble = div()
            .px(px(TIP_PAD_X))
            .py(px(TIP_PAD_Y))
            .rounded(px(TIP_RADIUS))
            .bg(tip_bg(window))
            .text_color(tip_fg(window))
            .text_size(px(TIP_FONT_SIZE))
            .line_height(px(TIP_LINE))
            .whitespace_nowrap()
            .flex()
            .flex_col()
            .children(lines.iter().map(|line| div().child(line.clone())));

        let Some(anchor) = self.anchor else {
            return div()
                .pl(px(8.))
                .pt(px(10.))
                .child(bubble)
                .into_any_element();
        };

        // Shape the real text for the bubble width instead of estimating from
        // character counts, so CJK and proportional fonts stay centred.
        let style = window.text_style();
        let font = style.font();
        let text_w = lines
            .iter()
            .map(|line| {
                let runs = [TextRun {
                    len: line.len(),
                    font: font.clone(),
                    color: style.color,
                    ..Default::default()
                }];
                window
                    .text_system()
                    .shape_line(line.clone(), px(TIP_FONT_SIZE), &runs, None)
                    .width
            })
            .fold(px(0.), |a, b| a.max(b));
        let w = text_w + px(2. * TIP_PAD_X);
        let h = px(2. * TIP_PAD_Y + TIP_LINE * lines.len() as f32);
        let vp = window.viewport_size();
        let gap = px(TIP_GAP);
        let s = px(TIP_ARROW);

        // (bubble origin, arrow path builder)
        let (x, y, arrow): (Pixels, Pixels, Box<dyn Fn(&mut PathBuilder)>) =
            if self.side == TipSide::Right
                && (anchor.right() + gap + w <= vp.width || anchor.left() - gap - w < px(0.))
            {
                let x = anchor.right() + gap;
                let cy = anchor.center().y;
                let y = (cy - h / 2.).min(vp.height - h).max(px(0.));
                let tip_y = cy.max(y + px(10.)).min(y + h - px(10.));
                (
                    x,
                    y,
                    Box::new(move |p: &mut PathBuilder| {
                        p.move_to(point(x, tip_y - s));
                        p.line_to(point(x - s * 0.88, tip_y - px(0.8)));
                        p.line_to(point(x - s * 0.88, tip_y + px(0.8)));
                        p.line_to(point(x, tip_y + s));
                    }),
                )
            } else if self.side == TipSide::Right {
                let x = anchor.left() - gap - w;
                let cy = anchor.center().y;
                let y = (cy - h / 2.).min(vp.height - h).max(px(0.));
                let tip_y = cy.max(y + px(10.)).min(y + h - px(10.));
                let bx = x + w;
                (
                    x,
                    y,
                    Box::new(move |p: &mut PathBuilder| {
                        p.move_to(point(bx, tip_y - s));
                        p.line_to(point(bx + s * 0.88, tip_y - px(0.8)));
                        p.line_to(point(bx + s * 0.88, tip_y + px(0.8)));
                        p.line_to(point(bx, tip_y + s));
                    }),
                )
            } else {
                let cx = anchor.center().x;
                let x = (cx - w / 2.).min(vp.width - w).max(px(0.));
                let fits_below = anchor.bottom() + gap + h <= vp.height;
                let fits_above = anchor.top() - gap - h >= px(0.);
                let below = if self.side == TipSide::Above {
                    !fits_above
                } else {
                    fits_below
                };
                let y = if below {
                    anchor.bottom() + gap
                } else {
                    anchor.top() - gap - h
                };
                let tip_x = cx.max(x + px(10.)).min(x + w - px(10.));
                let (base, apex) = if below { (y, y - s) } else { (y + h, y + h + s) };
                (
                    x,
                    y,
                    Box::new(move |p: &mut PathBuilder| {
                        p.move_to(point(tip_x - s, base));
                        p.line_to(point(tip_x - px(0.8), apex + (base - apex) * 0.12));
                        p.line_to(point(tip_x + px(0.8), apex + (base - apex) * 0.12));
                        p.line_to(point(tip_x + s, base));
                    }),
                )
            };

        let o = self.origin;
        let bg = tip_bg(window);
        let arrow = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let mut path = PathBuilder::fill();
                arrow(&mut path);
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

/// Attach a tooltip to an element. The trigger's bounds, not the mouse,
/// decide where the bubble and its arrow are placed.
pub trait TipExt: Sized {
    /// Window chrome: below, shortcut in the language's own brackets.
    fn tip(self, text: &str, keys: Option<&str>) -> Self {
        let label = match keys {
            Some(keys) => format!("{text} ({keys})"),
            None => text.to_string(),
        };
        self.tip_label(label, TipSide::Below)
    }

    /// Document controls: above, in the editor's shortcut format.
    fn tip_above(self, text: &str, keys: Option<&str>) -> Self {
        self.tip_label(doc_tip(text, keys, None), TipSide::Above)
    }

    /// Document controls with an extra Markdown line, above.
    fn tip_md(self, text: &str, keys: Option<&str>, md: Option<&str>) -> Self {
        self.tip_label(doc_tip(text, keys, md), TipSide::Above)
    }

    /// Menu rows: to the right of the trigger.
    fn tip_right(self, text: &str, keys: Option<&str>) -> Self {
        self.tip_label(doc_tip(text, keys, None), TipSide::Right)
    }

    /// Already-formatted label with an explicit preferred side.
    fn tip_label(self, label: String, side: TipSide) -> Self;
}

impl TipExt for Stateful<Div> {
    fn tip_label(self, label: String, side: TipSide) -> Self {
        let label = SharedString::from(label);
        tip_with(self, side, move |_| Some(label.clone()))
    }
}

/// `"Name (keys)"` plus an optional `"Markdown: …"` second line.
pub fn doc_tip(text: &str, keys: Option<&str>, md: Option<&str>) -> String {
    let mut label = match keys {
        Some(keys) => format!("{text} ({keys})"),
        None => text.to_string(),
    };
    if let Some(md) = md {
        label.push_str("\nMarkdown: ");
        label.push_str(md);
    }
    label
}

/// Show the whole of an ellipsised text (e.g. a table cell) while the
/// pointer is on it, wrapping at 320pt and capping at 12 lines.
pub fn tip_cut_text(
    el: Stateful<Div>,
    text: SharedString,
    cut: impl Fn() -> bool + 'static,
) -> Stateful<Div> {
    tip_with(el, TipSide::Below, move |window| {
        if !cut() {
            return None;
        }
        let font = window.text_style().font();
        let mut wrapper = window.text_system().line_wrapper(font, px(TIP_FONT_SIZE));
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut at = 0;
            for boundary in wrapper.wrap_line(
                &[LineFragment::text(paragraph)],
                px(CUT_TIP_W),
                IndentAdjustment::NoIndent,
            ) {
                lines.push(paragraph[at..boundary.ix].trim_end().to_string());
                at = boundary.ix;
            }
            lines.push(paragraph[at..].to_string());
        }
        if lines.len() > CUT_TIP_LINES {
            lines.truncate(CUT_TIP_LINES);
            if let Some(last) = lines.last_mut() {
                last.push('…');
            }
        }
        Some(lines.join("\n").into())
    })
}

/// A tooltip anchored on `el`, whose label is computed when it is about to
/// show (returning `None` means no tooltip).
fn tip_with(
    el: Stateful<Div>,
    side: TipSide,
    label: impl Fn(&mut Window) -> Option<SharedString> + 'static,
) -> Stateful<Div> {
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let record = bounds.clone();
    let press = bounds.clone();
    // Radix closes a trigger's tooltip on pointerdown and keeps it closed
    // until the pointer leaves, so a menu opened by the press isn't covered.
    // The element is rebuilt every frame, so the press is keyed by bounds.
    el.child(
        canvas(
            move |b, window, _| {
                record.set(Some(b));
                if TIP_PRESSED.get() == Some(b) && !b.contains(&window.mouse_position()) {
                    TIP_PRESSED.set(None);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset(px(0.)),
    )
    .capture_any_mouse_down(move |_, _, _| TIP_PRESSED.set(press.get()))
    // shadcn's TooltipProvider: delayDuration = 0
    .tooltip_show_delay(std::time::Duration::ZERO)
    .tooltip(move |window, cx| {
        let origin = window.mouse_position() + point(px(1.), px(1.));
        let anchor = bounds.get();
        let label = label(window).unwrap_or_default();
        cx.new(|_| Tooltip {
            label,
            anchor,
            origin,
            side,
        })
        .into()
    })
}
