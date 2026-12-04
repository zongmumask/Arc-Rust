//! UI strings backed by the Rust translation table in `i18n_data.rs`, which is
//! maintained in this project.
//!
//! Call `tr("Key")`; when the current language has no translation, the key
//! itself (its English source) is returned. Set `ARC_LOCALE` to override the
//! system language, e.g. `ARC_LOCALE=zh-Hans`.

use std::borrow::Cow;
use std::sync::OnceLock;

#[path = "i18n_data.rs"]
mod i18n_data;
use i18n_data::TRANSLATIONS;

static LANGUAGE: OnceLock<String> = OnceLock::new();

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
    let language = LANGUAGE.get_or_init(preferred_language);
    if language == "en" {
        return Cow::Borrowed(key);
    }
    TRANSLATIONS
        .binary_search_by(|(candidate, _)| (*candidate).cmp(key))
        .ok()
        .and_then(|index| {
            TRANSLATIONS[index]
                .1
                .iter()
                .find(|(tag, _)| *tag == language.as_str())
                .map(|(_, text)| Cow::Borrowed(*text))
        })
        .unwrap_or(Cow::Borrowed(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_catalog_keys_and_aliases() {
        std::env::set_var("ARC_LOCALE", "zh-Hans");
        assert_eq!(tr("Save").as_ref(), "保存");
        assert_eq!(tr("Recents").as_ref(), "最近打开");
        assert_eq!(tr("No Recents").as_ref(), "没有最近打开的文件");
        assert_eq!(tr("Batch Processing").as_ref(), "批处理");
        assert_eq!(tr("No such key").as_ref(), "No such key");
    }
}
