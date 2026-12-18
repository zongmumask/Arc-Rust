//! Persistent signature library, mirroring Swift `SignatureLibrary`.
//!
//! Signatures are stored as transparent PNG bytes (the same representation
//! macOS keeps in `UserDefaults`) and are placed as image stamps with
//! `/Name=/SignatureImage`. Typed signatures are rasterised by the engine;
//! drawn signatures are rasterised here.

use arc_pdf_model::Vec2;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{env, fs, io::Cursor, path::PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignatureItem {
    pub id: String,
    pub name: String,
    /// Base64 PNG, mirroring Swift `SignatureLibraryItem.imageData`.
    pub png: String,
}

impl SignatureItem {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        STANDARD.decode(self.png.as_bytes()).ok()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SignatureLibrary {
    #[serde(default)]
    pub items: Vec<SignatureItem>,
    #[serde(default)]
    pub current: Option<String>,
}

impl SignatureLibrary {
    pub fn load() -> Self {
        let Some(path) = store_path() else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = store_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
    }

    pub fn add(&mut self, name: impl Into<String>, png: Vec<u8>) -> String {
        let item = SignatureItem {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            png: STANDARD.encode(png),
        };
        let id = item.id.clone();
        self.items.push(item);
        self.current = Some(id.clone());
        self.save();
        id
    }

    pub fn remove(&mut self, id: &str) {
        self.items.retain(|item| item.id != id);
        if self.current.as_deref() == Some(id) {
            self.current = self.items.last().map(|item| item.id.clone());
        }
        self.save();
    }

    pub fn set_current(&mut self, id: &str) {
        self.current = Some(id.to_string());
        self.save();
    }

    pub fn current(&self) -> Option<&SignatureItem> {
        let id = self.current.as_deref()?;
        self.items.iter().find(|item| item.id == id)
    }

    pub fn current_bytes(&self) -> Option<Vec<u8>> {
        self.current()?.bytes()
    }
}

fn store_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    base.map(|dir| dir.join("Arc PDF").join("signatures.json"))
}

/// Rasterise a drawn signature into a transparent PNG. Strokes are collected
/// in the popover's local pixel space, with no platform text dependency.
pub fn rasterize_strokes(points: &[Vec2]) -> Option<Vec<u8>> {
    if points.len() < 2 {
        return None;
    }
    let min_x = points.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let min_y = points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let max_x = points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let max_y = points.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    let padding = 12.0_f32;
    let width = (max_x - min_x + padding * 2.0).ceil().max(32.0) as u32;
    let height = (max_y - min_y + padding * 2.0).ceil().max(32.0) as u32;
    let mut image = RgbaImage::new(width, height);

    let radius = 2.0_f32;
    for pair in points.windows(2) {
        let start = (pair[0].x - min_x + padding, pair[0].y - min_y + padding);
        let end = (pair[1].x - min_x + padding, pair[1].y - min_y + padding);
        let distance = ((end.0 - start.0).powi(2) + (end.1 - start.1).powi(2)).sqrt();
        let steps = distance.ceil().max(1.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let x = start.0 + (end.0 - start.0) * t;
            let y = start.1 + (end.1 - start.1) * t;
            for dy in -radius as i32..=radius as i32 {
                for dx in -radius as i32..=radius as i32 {
                    if (dx * dx + dy * dy) as f32 > radius * radius {
                        continue;
                    }
                    let px = (x as i32) + dx;
                    let py = (y as i32) + dy;
                    if px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
                        image.put_pixel(px as u32, py as u32, image::Rgba([0, 0, 0, 255]));
                    }
                }
            }
        }
    }
    let mut png = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .ok()?;
    Some(png)
}
