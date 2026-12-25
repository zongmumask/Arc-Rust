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
mod pending_edit;
mod scrollbar;
mod signature;
mod watermark;
mod window_chrome;
mod i18n;
mod workmode_toolbar;
mod pdf_toolbar;
mod dock_reopen;
mod logger;
mod native_glass;
mod native_menu;
mod theme;

use app::{initial_pdf_paths, ArcPdfApp};
use std::sync::atomic::{AtomicBool, Ordering};

static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn request_quit() {
    QUIT_REQUESTED.store(true, Ordering::SeqCst);
}

fn main() -> eframe::Result {
    logger::init();
    dock_reopen::install_delegate();
    dock_reopen::clear_request();
    let mut first_launch = true;
    loop {
        let initial_paths = if first_launch {
            initial_pdf_paths()
        } else {
            Vec::new()
        };
        first_launch = false;
        let viewport = egui::ViewportBuilder::default()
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
        )?;
        if QUIT_REQUESTED.load(Ordering::SeqCst) || !cfg!(target_os = "macos") {
            break;
        }
        dock_reopen::wait_for_reopen();
    }
    Ok(())
}
