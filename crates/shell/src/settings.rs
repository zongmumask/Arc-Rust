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

/// Persisted AI settings, mirroring `PreferencesManager` + `CustomAIProviderStore`.
/// API keys are stored in plaintext JSON by design (user chose plaintext over
/// keychain in the Rust port).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiSettings {
    #[serde(default = "default_ai_provider")]
    pub provider: String,
    #[serde(default)]
    pub api_keys: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub models: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub enabled_models: std::collections::HashMap<String, Vec<String>>,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_response_language")]
    pub response_language: String,
    #[serde(default = "default_translation_language")]
    pub translation_language: String,
    #[serde(default)]
    pub custom_providers: Vec<CustomProviderSettings>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomProviderSettings {
    pub id: String,
    pub name: String,
    pub api_type: String,
    pub base_url: String,
    pub api_key: String,
    pub models: Vec<String>,
    pub enabled_models: Vec<String>,
    #[serde(default)]
    pub auth_header: Option<String>,
}

fn default_ai_provider() -> String {
    "openai".into()
}
fn default_temperature() -> f32 {
    0.7
}
fn default_response_language() -> String {
    "auto".into()
}
fn default_translation_language() -> String {
    "zh-Hans".into()
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            provider: default_ai_provider(),
            api_keys: Default::default(),
            models: Default::default(),
            enabled_models: Default::default(),
            temperature: default_temperature(),
            response_language: default_response_language(),
            translation_language: default_translation_language(),
            custom_providers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    default_page_zoom: DefaultPageZoom,
    #[serde(default = "default_sidebar_open")]
    pdf_sidebar_open: bool,
    #[serde(default = "default_sidebar_width")]
    pdf_sidebar_width: f32,
    #[serde(default = "default_inspector_width")]
    pdf_inspector_width: f32,
    #[serde(default)]
    ai: AiSettings,
}

fn default_sidebar_open() -> bool {
    false
}
fn default_sidebar_width() -> f32 {
    250.0
}
fn default_inspector_width() -> f32 {
    280.0
}

impl Default for Store {
    fn default() -> Self {
        Self {
            default_page_zoom: DefaultPageZoom::FitWidth,
            pdf_sidebar_open: default_sidebar_open(),
            pdf_sidebar_width: default_sidebar_width(),
            pdf_inspector_width: default_inspector_width(),
            ai: AiSettings::default(),
        }
    }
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

// --- AI settings (plaintext by design) ---

pub fn ai_settings() -> AiSettings {
    load().ai
}

pub fn set_ai_settings(ai: AiSettings) {
    let mut store = load();
    store.ai = ai;
    save(&store);
}

pub fn ai_api_key(provider: &str) -> String {
    load()
        .ai
        .api_keys
        .get(provider)
        .cloned()
        .unwrap_or_default()
}

pub fn set_ai_api_key(provider: &str, key: &str) {
    let mut store = load();
    store
        .ai
        .api_keys
        .insert(provider.to_string(), key.to_string());
    save(&store);
}

/// Persisted PDF window inspector width.
pub fn pdf_inspector_width() -> f32 {
    load().pdf_inspector_width
}

pub fn set_pdf_inspector_width(width: f32) {
    if !width.is_finite() || width <= 0.0 {
        return;
    }
    let mut store = load();
    store.pdf_inspector_width = width;
    save(&store);
}
