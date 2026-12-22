//! Persisted AI settings, mirroring old GPUI `crates/shell/src/settings.rs`.
//! API keys are stored in plaintext JSON by design, matching the old port.

use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiSettings {
    #[serde(default = "default_provider")]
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

fn default_provider() -> String {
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
            provider: default_provider(),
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

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct Store {
    #[serde(default)]
    ai: AiSettings,
    /// Preserve keys written by the old GPUI settings store.
    #[serde(flatten)]
    extra: std::collections::HashMap<String, serde_json::Value>,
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

pub fn ai_settings() -> AiSettings {
    load().ai
}

pub fn set_ai_settings(ai: AiSettings) {
    let mut store = load();
    store.ai = ai;
    save(&store);
}
