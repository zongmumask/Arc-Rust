//! i18n-facing tooltip API for the PDF windows.
//!
//! The arrow bubble component itself lives in `arc_pdf_canvas::tooltip` so the
//! navigation tabs inside `PdfView` can use the exact same tooltip. This
//! module adds translation and language-specific shortcut brackets on top,
//! keeping the window/toolbar call sites unchanged.

pub use arc_pdf_canvas::tooltip::{tip_cut_text, TipSide, Tooltip};

use crate::i18n::{language, tr};
use gpui::{Div, Stateful};

/// Translated label with the shortcut in the language's own brackets.
pub fn tip_label_text(text: &'static str, keys: Option<&str>) -> String {
    let text = tr(text);
    match keys {
        Some(keys) => match language() {
            "zh-Hans" | "zh-Hant" | "ja" => format!("{text}（{keys}）"),
            _ => format!("{text} ({keys})"),
        },
        None => text.into_owned(),
    }
}

/// `"Name (keys)"` plus an optional `"Markdown: …"` line, both translated.
pub fn doc_tip(text: &'static str, keys: Option<&str>, md: Option<&'static str>) -> String {
    let mut label = tip_label_text(text, keys);
    if let Some(md) = md {
        label.push_str("\nMarkdown: ");
        label.push_str(&tr(md));
    }
    label
}

/// Attach a tooltip with i18n. Forwards to the shared component in `arc-pdf-canvas`.
pub trait TipExt: Sized {
    /// Window chrome: below the trigger.
    fn tip(self, text: &'static str, keys: Option<&str>) -> Self;
    /// Document controls: above the trigger.
    fn tip_above(self, text: &'static str, keys: Option<&str>) -> Self;
    /// Document controls with an extra Markdown line, above.
    fn tip_md(self, text: &'static str, keys: Option<&str>, md: Option<&'static str>) -> Self;
    /// Menu rows: to the right of the trigger.
    fn tip_right(self, text: &'static str, keys: Option<&str>) -> Self;
    /// Already-formatted label with an explicit preferred side.
    fn tip_label(self, label: String, side: TipSide) -> Self;
}

impl TipExt for Stateful<Div> {
    fn tip(self, text: &'static str, keys: Option<&str>) -> Self {
        arc_pdf_canvas::tooltip::TipExt::tip_label(self, tip_label_text(text, keys), TipSide::Below)
    }

    fn tip_above(self, text: &'static str, keys: Option<&str>) -> Self {
        arc_pdf_canvas::tooltip::TipExt::tip_label(self, doc_tip(text, keys, None), TipSide::Above)
    }

    fn tip_md(self, text: &'static str, keys: Option<&str>, md: Option<&'static str>) -> Self {
        arc_pdf_canvas::tooltip::TipExt::tip_label(self, doc_tip(text, keys, md), TipSide::Above)
    }

    fn tip_right(self, text: &'static str, keys: Option<&str>) -> Self {
        arc_pdf_canvas::tooltip::TipExt::tip_label(self, doc_tip(text, keys, None), TipSide::Right)
    }

    fn tip_label(self, label: String, side: TipSide) -> Self {
        arc_pdf_canvas::tooltip::TipExt::tip_label(self, label, side)
    }
}
