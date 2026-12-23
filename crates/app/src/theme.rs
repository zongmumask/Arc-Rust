//! Shared visual tokens. Change `ACCENT_RGB` to re-theme the whole shell.

use egui::Color32;

pub const TOOLBAR_ICON_SIZE: f32 = 22.0;
/// Distance from the top of the window to the top of a titlebar toolbar icon.
/// Taken from the Library toolbar so the PDF toolbar and sidebar header share
/// the same vertical baseline.
pub const TOOLBAR_ICON_TOP_INSET: f32 = 11.0;

/// Shared window chrome metrics.
pub const TITLEBAR_HEIGHT: f32 = 42.0;
pub const TRAFFIC_LIGHTS_WIDTH: f32 = 92.0;
pub const TRAFFIC_LIGHTS_INSET: f32 = 18.0;
pub const SPLIT_HIT_WIDTH: f32 = 15.0;
pub const SPLIT_LINE_WIDTH: f32 = 2.0;

pub const ACCENT_RGB: (u8, u8, u8) = (0, 122, 255);

pub const ACCENT: Color32 = Color32::from_rgb(ACCENT_RGB.0, ACCENT_RGB.1, ACCENT_RGB.2);

pub fn accent_alpha(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(ACCENT_RGB.0, ACCENT_RGB.1, ACCENT_RGB.2, alpha)
}
