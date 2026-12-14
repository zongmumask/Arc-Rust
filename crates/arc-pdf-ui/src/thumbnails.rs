//! PDF first-page thumbnails for the Library, rendered by the shared PDFium
//! engine. The cache key carries the file version (mtime + size), so an edit
//! that changes the first page or deletes it cannot reuse a stale image.

use arc_pdf_core::PageId;
use gpui::{Image, ImageFormat};
use image::codecs::png::PngEncoder;
use image::imageops::{overlay, resize, FilterType};
use image::{ExtendedColorType, ImageEncoder, Rgba};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ThumbnailKind {
    Gallery,
    List,
}

impl ThumbnailKind {
    fn target(self) -> (u32, u32) {
        match self {
            Self::Gallery => (360, 540),
            Self::List => (80, 112),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct ThumbnailKey {
    path: PathBuf,
    modified_ns: u128,
    len: u64,
    kind: ThumbnailKind,
}

/// A versioned cache key. `None` means the file is gone and no thumbnail can
/// be produced, so callers should keep showing the placeholder.
pub fn key_for(path: &Path, kind: ThumbnailKind) -> Option<ThumbnailKey> {
    let meta = std::fs::metadata(path).ok()?;
    let modified_ns = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(ThumbnailKey {
        path: path.to_path_buf(),
        modified_ns,
        len: meta.len(),
        kind,
    })
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// PDFium rasters are BGRA (the byte order GPUI's atlas uploads). PNG and
/// `RgbaImage` expect RGBA, and GPUI's PNG decoder swaps R/B again on load,
/// so swap here or coloured content comes back red/blue inverted.
fn bgra_to_rgba(pixels: &mut [u8]) {
    for chunk in pixels.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
}

/// Render page 0 of `path` into a PNG-backed GPUI image fitted to the
/// thumbnail box. The document is opened afresh so edits are reflected.
pub fn generate(path: &Path, kind: ThumbnailKind) -> Option<Arc<Image>> {
    let (target_width, target_height) = kind.target();
    let raster = arc_pdf_runtime::render_thumbnail(path, PageId(0), target_width, target_height)?;
    let mut pixels = raster.pixels;
    bgra_to_rgba(&mut pixels);
    let source = image::RgbaImage::from_raw(
        raster.width as u32,
        raster.height as u32,
        pixels,
    )?;

    let width = source.width().min(target_width);
    let height = source.height().min(target_height);
    let fitted = resize(&source, width, height, FilterType::Lanczos3);
    let mut canvas = image::RgbaImage::from_pixel(target_width, target_height, Rgba([255, 255, 255, 255]));
    overlay(
        &mut canvas,
        &fitted,
        (target_width - width) as i64 / 2,
        (target_height - height) as i64 / 2,
    );

    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            canvas.as_raw(),
            target_width,
            target_height,
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(Arc::new(Image {
        format: ImageFormat::Png,
        bytes,
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_to_rgba_swaps_red_and_blue() {
        let mut pixels = vec![0x00, 0x10, 0xFF, 0xFF];
        bgra_to_rgba(&mut pixels);
        assert_eq!(pixels, vec![0xFF, 0x10, 0x00, 0xFF]);
    }

    #[test]
    fn renders_first_page_of_a_pdf() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let image = generate(&path, ThumbnailKind::List).expect("first-page thumbnail");
        assert!(!image.bytes.is_empty());
        assert_eq!(image.format, ImageFormat::Png);
    }
}
