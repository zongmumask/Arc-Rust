//! PDF first-page thumbnails for the Library, rendered by the shared PDFium
//! engine. The cache key carries the file version (mtime + size), so an edit
//! that changes the first page or deletes it cannot reuse a stale image.

use arc_pdf_model::PageId;
use image::imageops::{overlay, resize, FilterType};
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};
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

#[derive(Clone, Debug)]
pub struct GeneratedThumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// PDFium rasters use BGRA byte order; egui/RgbaImage expect RGBA.
fn bgra_to_rgba(pixels: &mut [u8]) {
    for chunk in pixels.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
}

/// Render page 0 of `path` into RGBA pixels fitted to the thumbnail box.
/// The document is opened afresh so edits are reflected.
pub fn generate(path: &Path, kind: ThumbnailKind) -> Option<GeneratedThumbnail> {
    let (target_width, target_height) = kind.target();
    let raster = arc_pdf_worker::render_thumbnail(path, PageId(0), target_width, target_height)?;
    let mut pixels = raster.pixels;
    bgra_to_rgba(&mut pixels);
    let source = RgbaImage::from_raw(raster.width as u32, raster.height as u32, pixels)?;

    let width = source.width().min(target_width);
    let height = source.height().min(target_height);
    let fitted = resize(&source, width, height, FilterType::Lanczos3);
    let mut canvas =
        RgbaImage::from_pixel(target_width, target_height, Rgba([255, 255, 255, 255]));
    overlay(
        &mut canvas,
        &fitted,
        (target_width - width) as i64 / 2,
        (target_height - height) as i64 / 2,
    );

    Some(GeneratedThumbnail {
        width: target_width,
        height: target_height,
        rgba: canvas.into_raw(),
    })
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
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let image = generate(&path, ThumbnailKind::List).expect("first-page thumbnail");
        assert_eq!(image.width, 80);
        assert_eq!(image.height, 112);
        assert_eq!(image.rgba.len(), 80 * 112 * 4);
    }
}
