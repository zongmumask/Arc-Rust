//! X11 window icon; Wayland launchers use the desktop entry and app id.

use std::sync::Arc;

const ICON: &[u8] = include_bytes!("../../../../assets/AppIcon.png");

/// The app icon decoded for GPUI's `WindowOptions.icon` (X11 only).
pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    let icon = image::load_from_memory(ICON).ok()?.to_rgba8();
    Some(Arc::new(icon))
}
