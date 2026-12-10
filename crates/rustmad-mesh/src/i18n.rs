//! Radio messages in the application language (`[ui] lang` of the core).

use std::collections::HashMap;
use std::sync::OnceLock;

const EN: &str = include_str!("../locales/en.toml");
const RU: &str = include_str!("../locales/ru.toml");

fn table(lang: &str) -> &'static HashMap<String, String> {
    static TABLES: OnceLock<(HashMap<String, String>, HashMap<String, String>)> = OnceLock::new();
    let (en, ru) = TABLES.get_or_init(|| {
        let load = |raw: &str| toml::from_str::<HashMap<String, String>>(raw).unwrap_or_default();
        (load(EN), load(RU))
    });
    if lang == "ru" {
        ru
    } else {
        en
    }
}

/// The message `key` in `lang`; an unknown language — English; an unknown key — the key.
pub fn tr(lang: &str, key: &str) -> String {
    table(lang)
        .get(key)
        .or_else(|| table("en").get(key))
        .cloned()
        .unwrap_or_else(|| key.to_string())
}
