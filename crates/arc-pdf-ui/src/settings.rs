//! Persisted user preferences, mirroring ArcPDF-macOS `UserPreferences`.
//!
//! Stored as JSON next to the other app data so it survives restarts without
//! depending on platform-specific preference APIs.

use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf};

/// Mirrors Swift `DefaultPageZoomMode` (raw values 0 = fit width, 1 = fit page).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefaultPageZoom {
    #[default]
    FitWidth,
    FitPage,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    default_page_zoom: DefaultPageZoom,
    #[serde(default = "default_sidebar_open")]
    pdf_sidebar_open: bool,
    #[serde(default = "default_sidebar_width")]
    pdf_sidebar_width: f32,
}

fn default_sidebar_open() -> bool {
    false
}
fn default_sidebar_width() -> f32 {
    250.0
}

impl Default for Store {
    fn default() -> Self {
        Self {
            default_page_zoom: DefaultPageZoom::FitWidth,
            pdf_sidebar_open: default_sidebar_open(),
            pdf_sidebar_width: default_sidebar_width(),
        }
    }
}

fn store_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        });
    base.map(|dir| dir.join("Arc PDF").join("settings.json"))
}

fn load() -> Store {
    let Some(path) = store_path() else {
        return Store::default();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Store::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(store: &Store) {
    let Some(path) = store_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(store) {
        let _ = fs::write(path, text);
    }
}

pub fn default_page_zoom() -> DefaultPageZoom {
    load().default_page_zoom
}

pub fn set_default_page_zoom(mode: DefaultPageZoom) {
    let mut store = load();
    store.default_page_zoom = mode;
    save(&store);
}

/// Persisted PDF window sidebar state.
pub fn pdf_sidebar() -> (bool, f32) {
    let store = load();
    (store.pdf_sidebar_open, store.pdf_sidebar_width)
}

pub fn set_pdf_sidebar(open: bool, width: f32) {
    if !width.is_finite() || width <= 0.0 {
        return;
    }
    let mut store = load();
    store.pdf_sidebar_open = open;
    store.pdf_sidebar_width = width;
    save(&store);
}
