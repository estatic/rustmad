//! Application language: built-in message catalogs `locales/<lang>.toml`.
//! Lookup order: the language → `en` → `ru` → the key itself.

use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Ru,
    En,
    Pl,
    De,
}

pub const ALL: [Lang; 4] = [Lang::Ru, Lang::En, Lang::Pl, Lang::De];

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
            Lang::Pl => "pl",
            Lang::De => "de",
        }
    }

    /// Name in English (for the line to the assistant).
    pub fn english_name(self) -> &'static str {
        match self {
            Lang::Ru => "Russian",
            Lang::En => "English",
            Lang::Pl => "Polish",
            Lang::De => "German",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Lang::Ru => include_str!("../locales/ru.toml"),
            Lang::En => include_str!("../locales/en.toml"),
            Lang::Pl => include_str!("../locales/pl.toml"),
            Lang::De => include_str!("../locales/de.toml"),
        }
    }
}

impl std::str::FromStr for Lang {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        ALL.into_iter()
            .find(|l| l.code() == s.trim())
            .ok_or_else(|| format!("unknown language {s:?}: use ru, en, pl or de"))
    }
}

type Catalog = HashMap<String, String>;

fn flatten(prefix: &str, v: &toml::Value, out: &mut Catalog) {
    match v {
        toml::Value::Table(t) => {
            for (k, v) in t {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(&key, v, out);
            }
        }
        toml::Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        other => {
            out.insert(prefix.to_string(), other.to_string());
        }
    }
}

fn catalog(l: Lang) -> &'static Catalog {
    static CATS: OnceLock<HashMap<Lang, Catalog>> = OnceLock::new();
    let cats = CATS.get_or_init(|| {
        ALL.into_iter()
            .map(|l| {
                let v: toml::Value = toml::from_str(l.source())
                    .unwrap_or_else(|e| panic!("locales/{}.toml: {e}", l.code()));
                let mut c = Catalog::new();
                flatten("", &v, &mut c);
                (l, c)
            })
            .collect()
    });
    &cats[&l]
}

/// All keys of a catalog.
pub fn keys(l: Lang) -> Vec<String> {
    catalog(l).keys().cloned().collect()
}

/// Text for `key`, or `None`. Order: the language → `en` → `ru`.
pub fn lookup(l: Lang, key: &str) -> Option<&'static str> {
    [l, Lang::En, Lang::Ru]
        .into_iter()
        .find_map(|c| catalog(c).get(key).map(String::as_str))
}

/// Text for `key`; unknown key — the key itself.
pub fn t(l: Lang, key: &'static str) -> &'static str {
    lookup(l, key).unwrap_or(key)
}

/// Text for `key` with `{name}` placeholders replaced.
pub fn tf(l: Lang, key: &'static str, args: &[(&str, &str)]) -> String {
    let mut s = t(l, key).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// Keys with a prefix and their texts (for JSON embedded in pages).
pub fn with_prefix(l: Lang, prefix: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    let mut ks: Vec<&String> = catalog(Lang::Ru)
        .keys()
        .chain(catalog(Lang::En).keys())
        .filter(|k| k.starts_with(prefix))
        .collect();
    ks.sort();
    ks.dedup();
    for k in ks {
        out.insert(k.clone(), lookup(l, k).unwrap_or_default().into());
    }
    out
}

/// Escaping for the place where a text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Esc {
    /// HTML text and attribute values.
    Html,
    /// Inside a JS string literal (any quote type).
    Js,
    /// Inside a JSON string.
    Json,
}

fn escape(s: &str, esc: Esc) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match (esc, c) {
            (Esc::Html, '&') => out.push_str("&amp;"),
            (Esc::Html, '<') => out.push_str("&lt;"),
            (Esc::Html, '>') => out.push_str("&gt;"),
            (Esc::Html, '"') => out.push_str("&quot;"),
            (Esc::Js, '\\') => out.push_str("\\\\"),
            (Esc::Js, '"') => out.push_str("\\\""),
            (Esc::Js, '\'') => out.push_str("\\'"),
            (Esc::Js, '`') => out.push_str("\\`"),
            (Esc::Js, '\n') => out.push_str("\\n"),
            (Esc::Json, '\\') => out.push_str("\\\\"),
            (Esc::Json, '"') => out.push_str("\\\""),
            (Esc::Json, '\n') => out.push_str("\\n"),
            (_, c) => out.push(c),
        }
    }
    out
}

/// Replaces markers `@@key@@` with catalog texts and `@@lang@@` with the
/// language code. Unknown markers stay as they are.
pub fn localize(l: Lang, text: &str, esc: Esc) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("@@") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let end = after.find("@@");
        let key = end.map(|e| &after[..e]);
        let valid = key.is_some_and(|k| {
            !k.is_empty()
                && k.len() <= 64
                && k.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
        });
        match (valid, key, end) {
            (true, Some("lang"), Some(e)) => {
                out.push_str(l.code());
                rest = &after[e + 2..];
            }
            (true, Some(k), Some(e)) if lookup(l, k).is_some() => {
                out.push_str(&escape(lookup(l, k).unwrap_or_default(), esc));
                rest = &after[e + 2..];
            }
            _ => {
                out.push_str("@@");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
