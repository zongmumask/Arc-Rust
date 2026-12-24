use egui::{Color32, ColorImage, Context, SizeHint, TextureHandle, TextureOptions};

pub fn white_icon(
    ctx: &Context,
    bytes: &[u8],
    name: &str,
    size_pt: f32,
) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point().max(1.0);
    // Rasterize at 2x device resolution so LINEAR minification antialiases
    // thin 1-unit SVG strokes instead of blurring them at 1:1 texel mapping.
    let side = (size_pt * ppp * 2.0).ceil() as u32;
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
