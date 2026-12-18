//! UI strings backed by the Rust translation table in `data.rs`, which is
//! maintained in this project.
//!
//! Call `tr("Key")`; when the current language has no translation, the key
//! itself (its English source) is returned. Set `ARC_LOCALE` to override the
//! system language, e.g. `ARC_LOCALE=zh-Hans`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

mod data;
use data::TRANSLATIONS;

static LANGUAGE: OnceLock<String> = OnceLock::new();
// The catalog is not strictly sorted (storyboard-id keys are mixed in), so a
// hash index is used instead of binary search to avoid missing translations.
static INDEX: OnceLock<HashMap<&'static str, &'static [(&'static str, &'static str)]>> =
    OnceLock::new();

fn index() -> &'static HashMap<&'static str, &'static [(&'static str, &'static str)]> {
    INDEX.get_or_init(|| TRANSLATIONS.iter().copied().collect())
}

fn normalize(locale: &str) -> String {
    let value = locale.replace('_', "-").to_lowercase();
    let base = value.split('-').next().unwrap_or_default();
    match base {
        "zh" => {
            if value.contains("hant")
                || value.contains("-tw")
                || value.contains("-hk")
                || value.contains("-mo")
            {
                "zh-Hant"
            } else {
                "zh-Hans"
            }
            .into()
        }
        "pt" => "pt-BR".into(),
        "ja" | "ko" | "de" | "fr" | "it" | "es" | "ru" | "uk" => base.into(),
        _ => "en".into(),
    }
}

fn preferred_language() -> String {
    if let Ok(locale) = std::env::var("ARC_LOCALE") {
        return normalize(&locale);
    }
    normalize(&sys_locale::get_locale().unwrap_or_default())
}

pub fn tr(key: &'static str) -> Cow<'static, str> {
    lookup(key, LANGUAGE.get_or_init(preferred_language))
}

/// Current normalized language tag (e.g. `en`, `zh-Hans`).
pub fn language() -> &'static str {
    LANGUAGE.get_or_init(preferred_language)
}

fn lookup(key: &'static str, language: &str) -> Cow<'static, str> {
    index()
        .get(key)
        .and_then(|pairs| {
            pairs
                .iter()
                .find(|(tag, _)| *tag == language)
                .map(|(_, text)| Cow::Borrowed(*text))
        })
        .unwrap_or(Cow::Borrowed(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_english_keys_from_catalog() {
        assert_eq!(lookup("settings.section.general", "en").as_ref(), "General");
        assert_eq!(
            lookup("settings.general.defaultPageZoom", "en").as_ref(),
            "Default Page Zoom"
        );
        assert_eq!(lookup("Save", "en").as_ref(), "Save");
        assert_eq!(lookup("pages.insertPage", "en").as_ref(), "Insert Page");
        assert_eq!(lookup("pages.appendFile", "en").as_ref(), "Append File");
        assert_eq!(lookup("pages.rotate", "en").as_ref(), "Rotate");
        assert_eq!(lookup("pages.paste", "en").as_ref(), "Paste");
        assert_eq!(lookup("pages.extract", "en").as_ref(), "Extract");
        assert_eq!(lookup("pages.exit", "en").as_ref(), "Exit");
    }

    #[test]
    fn resolves_catalog_keys_and_aliases() {
        std::env::set_var("ARC_LOCALE", "zh-Hans");
        assert_eq!(tr("Save").as_ref(), "保存");
        assert_eq!(tr("Recents").as_ref(), "最近打开");
        assert_eq!(tr("No Recents").as_ref(), "没有最近打开的文件");
        assert_eq!(tr("Batch Processing").as_ref(), "批处理");
        assert_eq!(tr("No such key").as_ref(), "No such key");
        // Regression: settings keys were shown raw when the catalog was
        // binary-searched but not strictly sorted.
        assert_eq!(tr("settings.section.general").as_ref(), "通用");
        assert_eq!(tr("settings.general.defaultPageZoom").as_ref(), "默认页面缩放");
        assert_eq!(tr("Fit Width").as_ref(), "适合宽度");
    }
}
