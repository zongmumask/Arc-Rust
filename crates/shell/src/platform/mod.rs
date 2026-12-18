//! OS-specific integration for the Arc PDF reader.
//!
//! GPUI stays platform-neutral; dock icons, native window teardown, window
//! icons and native materials live here behind `#[cfg(target_os = ...)]`.

#[cfg(target_os = "macos")]
mod app_icon;
#[cfg(target_os = "macos")]
mod context_actions;
mod native;
#[cfg(target_os = "macos")]
mod sidebar;
#[cfg(target_os = "linux")]
mod window_icon;

#[cfg(target_os = "macos")]
pub use app_icon::set_dock_icon;
pub use native::native_close;
#[cfg(target_os = "macos")]
pub use sidebar::NativeSidebarGlass;
#[cfg(not(target_os = "macos"))]
pub use stub::NativeSidebarGlass;
#[cfg(target_os = "linux")]
pub use window_icon::window_icon;

#[cfg(target_os = "macos")]
pub(crate) use context_actions::{
    native_lookup, native_open_url, native_print, native_set_default_pdf_app, native_share,
    native_show_in_finder, native_speak, native_translate,
};
#[cfg(not(target_os = "macos"))]
pub(crate) use stub::{
    native_lookup, native_print, native_share, native_show_in_finder, native_speak,
    native_translate,
};

#[cfg(not(target_os = "macos"))]
mod stub {
    use gpui::Window;

    /// No-op stand-in for macOS' native glass view.
    #[derive(Default)]
    pub struct NativeSidebarGlass;

    impl NativeSidebarGlass {
        pub fn right() -> Self {
            Self
        }

        pub fn supported() -> bool {
            false
        }

        pub fn sync(&self, _width: f32, _window: &Window, _dark: bool) {}
    }

    pub(crate) fn native_lookup(_text: &str) {}
    pub(crate) fn native_translate(_text: &str) {}
    pub(crate) fn native_speak(_text: &str, _rate: f32) {}
    pub(crate) fn native_open_url(_url: &str) {}
    pub(crate) fn native_set_default_pdf_app() {}
    pub(crate) fn native_print() {}
    pub(crate) fn native_show_in_finder(_path: &std::path::Path) {}
    pub(crate) fn native_share(_path: &std::path::Path, _window: &Window) {}
}
