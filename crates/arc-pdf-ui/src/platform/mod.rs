//! OS-specific integration for the Arc PDF reader.
//!
//! GPUI stays platform-neutral; dock icons, native window teardown, window
//! icons and native materials live here behind `#[cfg(target_os = ...)]`.

#[cfg(target_os = "linux")]
mod window_icon;
#[cfg(target_os = "macos")]
mod app_icon;
mod native;
#[cfg(target_os = "macos")]
mod sidebar;

#[cfg(target_os = "macos")]
pub use app_icon::set_dock_icon;
pub use native::native_close;
#[cfg(target_os = "macos")]
pub use sidebar::NativeSidebarGlass;
#[cfg(not(target_os = "macos"))]
pub use stub::NativeSidebarGlass;
#[cfg(target_os = "linux")]
pub use window_icon::window_icon;

#[cfg(not(target_os = "macos"))]
mod stub {
    use gpui::Window;

    /// No-op stand-in for macOS' native glass view.
    #[derive(Default)]
    pub struct NativeSidebarGlass;

    impl NativeSidebarGlass {
        pub fn supported() -> bool {
            false
        }

        pub fn sync(&self, _width: f32, _window: &Window, _dark: bool) {}
    }
}
