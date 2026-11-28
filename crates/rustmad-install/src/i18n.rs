//! Installer messages: `locales/<lang>.toml`; pl/de and missing keys → en.

use std::collections::BTreeMap;

fn source(lang: &str) -> &'static str {
    match lang {
        "ru" => include_str!("../locales/ru.toml"),
        _ => include_str!("../locales/en.toml"),
    }
}

fn table(lang: &str) -> BTreeMap<String, String> {
    toml::from_str(source(lang)).expect("installer catalog is valid TOML")
}

/// Keys of a catalog, sorted.
pub fn keys(lang: &str) -> Vec<String> {
    table(lang).into_keys().collect()
}

/// Message for `key`; unknown key — the key.
pub fn t(lang: &str, key: &str) -> String {
    table(lang)
        .remove(key)
        .or_else(|| table("en").remove(key))
        .unwrap_or_else(|| key.to_string())
}
