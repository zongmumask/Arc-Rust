//! Turns the Arc-macOS String Catalogs into a compact static lookup table.
//!
//! The catalogs are Apple `.xcstrings` JSON. Only translated values are kept;
//! English is deliberately omitted so an unknown key keeps its English source
//! as the fallback.

use serde_json::Value;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::Path;

const CATALOGS: [&str; 2] = ["Localizable.xcstrings", "Main.xcstrings"];

/// Keys used by the Rust UI that already have a translation under another
/// key in the macOS catalog. Reuse those instead of adding new translations.
const ALIASES: [(&str, &str); 3] = [
    ("Recents", "Recently opened"),
    ("No Recents", "No recently opened files"),
    ("Choose a File", "Open File"),
];

fn add_catalog(
    path: &Path,
    table: &mut BTreeMap<String, BTreeMap<String, String>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let catalog: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    let Some(strings) = catalog.get("strings").and_then(Value::as_object) else {
        return Ok(());
    };
    for (key, entry) in strings {
        let Some(languages) = entry.get("localizations").and_then(Value::as_object) else {
            continue;
        };
        let row = table.entry(key.clone()).or_default();
        for (language, value) in languages {
            if language == "en" {
                continue;
            }
            let Some(text) = value
                .get("stringUnit")
                .and_then(|unit| unit.get("value"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            if !text.is_empty() {
                row.entry(language.clone()).or_insert_with(|| text.to_owned());
            }
        }
    }
    Ok(())
}

fn main() {
    let dir = Path::new("../../assets/i18n");
    for name in CATALOGS {
        println!("cargo:rerun-if-changed={}", dir.join(name).display());
    }
    let mut table = BTreeMap::new();
    for name in CATALOGS {
        add_catalog(&dir.join(name), &mut table).expect("read String Catalog");
    }
    for (alias, source) in ALIASES {
        if let Some(values) = table.get(source).cloned() {
            table.entry(alias.to_owned()).or_insert(values);
        }
    }

    let mut out = String::from(
        "// Generated from assets/i18n by build.rs. Do not edit.\n\
         pub static TRANSLATIONS: &[(&str, &[(&str, &str)])] = &[\n",
    );
    for (key, languages) in &table {
        out.push_str(&format!("    ({:?}, &[", key));
        for (language, text) in &languages {
            out.push_str(&format!("({:?}, {:?}), ", language, text));
        }
        out.push_str("]),\n");
    }
    out.push_str("];\n");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR");
    fs::write(Path::new(&out_dir).join("translations.rs"), out).expect("write translations.rs");
}
