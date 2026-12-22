//! High-DPI SVG icon loading for egui.
//!
//! The old GPUI path rasterized icons at device scale. Here we do the same:
//! rasterize each SVG at `size_pt * pixels_per_point`, then tint it to white so
//! callers can apply their own color via `Image::tint`.

use egui::{Color32, ColorImage, Context, SizeHint, TextureHandle, TextureOptions};

pub fn white_icon(
    ctx: &Context,
    bytes: &[u8],
    name: &str,
    size_pt: f32,
) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point().max(1.0);
    let side = (size_pt * ppp).ceil() as u32;
    let image = egui_extras::image::load_svg_bytes_with_size(
        bytes,
        SizeHint::Size {
            width: side,
            height: side,
            maintain_aspect_ratio: true,
        },
        &Default::default(),
    )
    .ok()?;
    let pixels = image
        .pixels()
        .iter()
        .map(|pixel| Color32::from_white_alpha(pixel.a()))
        .collect();
    Some(ctx.load_texture(
        format!("{name}@{side}"),
        ColorImage::new(image.resolution(), pixels),
        TextureOptions::LINEAR,
    ))
}
