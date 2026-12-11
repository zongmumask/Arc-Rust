//! Local window frame persistence for Library and PDF windows.

use gpui::{point, px, size, Bounds, Pixels, Window, WindowBounds};
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Frame {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    library: Option<Frame>,
    pdf: Option<Frame>,
    settings: Option<Frame>,
}

#[derive(Clone, Copy)]
enum Kind {
    Library,
    Pdf,
    Settings,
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
    base.map(|dir| dir.join("Arc PDF").join("window_state.json"))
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

fn frame(kind: Kind) -> Option<Frame> {
    let store = load();
    match kind {
        Kind::Library => store.library,
        Kind::Pdf => store.pdf,
        Kind::Settings => store.settings,
    }
}

pub fn library_bounds(min_width: Pixels, min_height: Pixels) -> Option<Bounds<Pixels>> {
    bounds(frame(Kind::Library), min_width, min_height)
}

pub fn pdf_bounds(min_width: Pixels, min_height: Pixels) -> Option<Bounds<Pixels>> {
    bounds(frame(Kind::Pdf), min_width, min_height)
}

pub fn settings_bounds(min_width: Pixels, min_height: Pixels) -> Option<Bounds<Pixels>> {
    bounds(frame(Kind::Settings), min_width, min_height)
}

fn bounds(stored: Option<Frame>, min_width: Pixels, min_height: Pixels) -> Option<Bounds<Pixels>> {
    let stored = stored?;
    let width = stored.width.max(f32::from(min_width));
    let height = stored.height.max(f32::from(min_height));
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(Bounds::new(
        point(px(stored.x), px(stored.y)),
        size(px(width), px(height)),
    ))
}

pub fn remember_library(window: &mut Window) {
    remember(Kind::Library, window);
}

pub fn remember_pdf(window: &mut Window) {
    remember(Kind::Pdf, window);
}

pub fn remember_settings(window: &mut Window) {
    remember(Kind::Settings, window);
}

fn remember(kind: Kind, window: &mut Window) {
    let WindowBounds::Windowed(bounds) = window.window_bounds() else {
        return;
    };
    let frame = Frame {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    };
    if !frame.width.is_finite() || !frame.height.is_finite() || frame.width <= 0.0 || frame.height <= 0.0 {
        return;
    }
    let mut store = load();
    match kind {
        Kind::Library => store.library = Some(frame),
        Kind::Pdf => store.pdf = Some(frame),
        Kind::Settings => store.settings = Some(frame),
    }
    save(&store);
}
