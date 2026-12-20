//! Cross-platform recent-documents store, mirroring macOS
//! `RecentDocumentsStore`: newest first, deduplicated, capped at 50.

use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_COUNT: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecentEntry {
    pub path: PathBuf,
    pub starred: bool,
    pub last_opened: u64,
    /// Last viewed page index (0-based), mirroring macOS `RecentDocument.pageIndex`.
    #[serde(default)]
    pub page_index: usize,
    /// Vertical reading offset within that page, in PDF points from the page
    /// top. Mirrors macOS `RecentDocument.yOffset`.
    #[serde(default)]
    pub y_offset: f32,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    entries: Vec<RecentEntry>,
}

fn store_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base =
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    base.map(|dir| dir.join("Arc PDF").join("recent_documents.json"))
}

pub fn load() -> Vec<RecentEntry> {
    let Some(path) = store_path() else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Store>(&text)
        .map(|store| store.entries)
        .unwrap_or_default()
}

fn save(entries: &[RecentEntry]) {
    let Some(path) = store_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&Store {
        entries: entries.to_vec(),
    }) {
        let _ = fs::write(path, text);
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Remember a document as the most recent one, preserving its starred state.
pub fn record(path: &Path) {
    let mut entries = load();
    let now = now_millis();
    if let Some(index) = entries
        .iter()
        .position(|entry| entry.path.as_path() == path)
    {
        let mut entry = entries.remove(index);
        entry.last_opened = now;
        entries.insert(0, entry);
    } else {
        entries.insert(
            0,
            RecentEntry {
                path: path.to_path_buf(),
                starred: false,
                last_opened: now,
                page_index: 0,
                y_offset: 0.0,
            },
        );
    }
    entries.truncate(MAX_COUNT);
    save(&entries);
}

/// Reading position for a document, if it is in the recent-documents store.
pub fn reading_position(path: &Path) -> Option<(usize, f32)> {
    load()
        .into_iter()
        .find(|entry| entry.path.as_path() == path)
        .map(|entry| (entry.page_index, entry.y_offset))
}

/// Update only the reading position (page index + page-relative y offset).
/// Mirrors macOS `RecentDocumentsStore.updateReadingPosition`.
pub fn update_reading_position(path: &Path, page_index: usize, y_offset: f32) {
    let mut entries = load();
    if let Some(entry) = entries
        .iter_mut()
        .find(|entry| entry.path.as_path() == path)
    {
        entry.page_index = page_index;
        entry.y_offset = y_offset;
        save(&entries);
    }
}

/// Mark a document as just opened: bump `last_opened` and move it to the
/// front so it sorts to the top. Mirrors macOS `touchLastOpenedAt`.
pub fn touch_last_opened_at(path: &Path) {
    let mut entries = load();
    if let Some(index) = entries
        .iter()
        .position(|entry| entry.path.as_path() == path)
    {
        let mut entry = entries.remove(index);
        entry.last_opened = now_millis();
        entries.insert(0, entry);
        save(&entries);
    }
}

pub fn set_starred(path: &Path, starred: bool) {
    let mut entries = load();
    if let Some(entry) = entries
        .iter_mut()
        .find(|entry| entry.path.as_path() == path)
    {
        entry.starred = starred;
        save(&entries);
    }
}

/// Remove all recent documents (`File ▸ Open Recent ▸ Clear Menu`).
pub fn clear() {
    save(&[]);
}
