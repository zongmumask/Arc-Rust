//! About panel, mirroring `NSApp.orderFrontStandardAboutPanel` with the
//! "Powered by PDFium" credit.

use gpui::prelude::*;
use gpui::*;

use crate::chrome::{chrome_window_options, ChromeOptions};

pub struct AboutWindow;

impl AboutWindow {
    pub fn open(cx: &mut App) {
        // About always opens centred, so it has no persisted frame key.
        let options = chrome_window_options(
            ChromeOptions {
                frame: None,
                title: "About Arc PDF".into(),
                default_size: size(px(420.), px(260.)),
                frame_min: size(px(420.), px(260.)),
                window_min_size: None,
                linux_app_id: None,
            },
            cx,
        );
        cx.open_window(options, |_, cx| cx.new(|_| Self)).ok();
    }
}

impl Render for AboutWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let fg = if dark { rgb(0xE7E7E7) } else { rgb(0x1D1D1F) };
        let muted = if dark { rgb(0x98989D) } else { rgb(0x6E6E73) };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .bg(if dark { rgb(0x1C1C1E) } else { rgb(0xF7F7F7) })
            .text_color(fg)
            .child(
                div()
                    .text_size(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(crate::APP_NAME),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("Powered by PDFium"),
            )
    }
}
