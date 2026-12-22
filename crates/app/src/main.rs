mod ai_settings;
mod batch_runner;
mod batch_window;
mod ai_panel;
mod app;
mod canvas;
mod edit_objects;
mod edit_session;
mod icons;
mod inspector;
mod library;
mod navigation;
mod overlays;
mod pages_view;
mod paint;
mod scrollbar;
mod signature;
mod watermark;
mod window_chrome;
mod i18n;
mod workmode_toolbar;
mod pdf_window;
mod dock_reopen;
mod logger;
mod native_glass;
mod native_menu;
mod theme;
mod window_state;

use app::{initial_pdf_paths, ArcPdfApp};

fn main() -> eframe::Result {
    logger::init();
    let initial_paths = initial_pdf_paths();
    let initial_key = if initial_paths.is_empty() {
        window_state::WindowFrameKey::Library
    } else {
        window_state::WindowFrameKey::Pdf
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Arc PDF")
        .with_icon(
            eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/AppIcon.png"))
                .expect("valid AppIcon.png"),
        )
        .with_title_shown(false)
        // Without this the opaque native titlebar material is painted over
        // the top of the content, hiding the toolbar row drawn there.
        .with_titlebar_shown(false)
        .with_fullsize_content_view(true)
        .with_titlebar_buttons_shown(true)
        .with_transparent(true)
        .with_inner_size([1280.0, 860.0])
        .with_min_inner_size([820.0, 600.0]);
    if let Some((pos, size)) = window_state::initial_frame(initial_key) {
        viewport = viewport
            .with_position([pos.x, pos.y])
            .with_inner_size([size.x, size.y]);
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        persistence_path: eframe::storage_dir("com.arc.pdf"),
        ..Default::default()
    };
    eframe::run_native(
        "Arc PDF",
        options,
        Box::new(move |cc| Ok(Box::new(ArcPdfApp::new(cc, initial_paths)))),
    )
}
