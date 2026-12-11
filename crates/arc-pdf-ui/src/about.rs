//! About panel, mirroring `NSApp.orderFrontStandardAboutPanel` with the
//! "Powered by PDFium" credit.

use gpui::prelude::*;
use gpui::*;

pub struct AboutWindow;

impl AboutWindow {
    pub fn open(cx: &mut App) {
        let bounds = WindowBounds::centered(None, size(px(420.), px(260.)), cx);
        let options = WindowOptions {
            window_bounds: Some(bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("About Arc PDF".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(20.), px(14.))),
            }),
            window_background: if cfg!(target_os = "macos") {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Opaque
            },
            ..Default::default()
        };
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
            .child(div().text_size(px(12.)).text_color(muted).child("Powered by PDFium"))
    }
}
