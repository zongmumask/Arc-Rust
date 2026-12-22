//! UI strings backed by the same translation table as the old GPUI shell.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

mod data;
use data::TRANSLATIONS;

static LANGUAGE: OnceLock<String> = OnceLock::new();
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
            if value.contains("hant") || value.contains("-tw") || value.contains("-hk") {
                "zh-Hant"
            } else {
                "zh-Hans"
            }
            .into()
        }
        "ja" | "ko" | "de" | "fr" | "it" | "es" | "ru" | "uk" => base.into(),
        _ => "en".into(),
    }
}

fn preferred_language() -> String {
    if let Ok(locale) = std::env::var("ARC_LOCALE") {
        return normalize(&locale);
    }
    let locale = std::env::var("LANG").unwrap_or_default();
    normalize(&locale)
}

pub fn tr(key: &'static str) -> Cow<'static, str> {
    let language = LANGUAGE.get_or_init(preferred_language);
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
