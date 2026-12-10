//! Каталог ZIM для загрузки: разбор ленты OPDS (Kiwix), списка файлов в папке зеркала,
//! подстановка зеркала, проверка имён файлов. Спека: `2026-12-10-zim-catalog-design.md`.

use serde::{Deserialize, Serialize};

/// Одна книга источника. `size == None` или `url == None` — книгу нельзя скачать.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub name: String,
    pub title: String,
    /// Коды языков как в каталоге (может быть список: `eng,rus`).
    pub language: String,
    pub category: String,
    pub flavour: String,
    /// `YYYY-MM`.
    pub date: String,
    pub size: Option<u64>,
    pub url: Option<String>,
    pub file: String,
}

/// Хосты загрузки Kiwix, которые заменяет выбранное зеркало.
const KIWIX_PREFIXES: [&str; 2] = [
    "https://download.kiwix.org/",
    "https://lb.download.kiwix.org/",
];

const ACQUISITION: &str = "http://opds-spec.org/acquisition/open-access";

/// Разбор ленты OPDS v2 (`/catalog/v2/entries`). Запись без ссылки на файл остаётся в
/// списке с `url == None`.
pub fn parse_opds(xml: &str) -> Result<Vec<CatalogEntry>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for entry in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("entry"))
    {
        let text = |tag: &str| {
            entry
                .children()
                .find(|n| n.has_tag_name(tag))
                .and_then(|n| n.text())
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let link = entry
            .children()
            .find(|n| n.has_tag_name("link") && n.attribute("rel") == Some(ACQUISITION));
        let url = link
            .and_then(|n| n.attribute("href"))
            .map(|h| h.strip_suffix(".meta4").unwrap_or(h).to_string())
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
        let size = link
            .and_then(|n| n.attribute("length"))
            .and_then(|l| l.parse().ok());
        let file = url
            .as_deref()
            .and_then(|u| u.rsplit('/').next())
            .unwrap_or_default()
            .to_string();
        let (url, file) = if valid_zim_file(&file) {
            (url, file)
        } else {
            (None, file)
        };
        let date = book_key(&file)
            .map(|(_, d)| d)
            .unwrap_or_else(|| text("updated").chars().take(7).collect());
        out.push(CatalogEntry {
            name: text("name"),
            title: text("title"),
            language: text("language"),
            category: text("category"),
            flavour: text("flavour"),
            date,
            size,
            url,
            file,
        });
    }
    Ok(out)
}

/// Разбор HTML-списка файлов (autoindex nginx/Apache). Берутся только ссылки на `*.zim`
/// в этой же папке. Размер — последнее число в строке ссылки, если оно есть.
pub fn parse_dir_listing(html: &str, base: &str) -> Vec<CatalogEntry> {
    let base = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    let mut out = Vec::new();
    for line in html.lines() {
        let Some(start) = line.find("href=\"") else {
            continue;
        };
        let rest = &line[start + 6..];
        let Some(end) = rest.find('"') else { continue };
        let href = &rest[..end];
        if href.contains('/') || href.contains(':') {
            continue;
        }
        let file = percent_encoding::percent_decode_str(href)
            .decode_utf8_lossy()
            .to_string();
        if !valid_zim_file(&file) || out.iter().any(|e: &CatalogEntry| e.file == file) {
            continue;
        }
        let after = rest[end..].rsplit("</a>").next().unwrap_or_default();
        let size = after
            .split_whitespace()
            .last()
            .and_then(|t| t.parse::<u64>().ok());
        let (name, date) = book_key(&file)
            .unwrap_or_else(|| (file.trim_end_matches(".zim").to_string(), String::new()));
        out.push(CatalogEntry {
            title: name.clone(),
            name,
            language: String::new(),
            category: String::new(),
            flavour: String::new(),
            date,
            size,
            url: Some(format!("{base}{file}")),
            file,
        });
    }
    out
}

/// Адрес файла через зеркало: заменяется только префикс хоста загрузки Kiwix.
pub fn mirror_url(url: &str, mirror: &str) -> String {
    let mirror = mirror.trim_end_matches('/');
    for p in KIWIX_PREFIXES {
        if let Some(rest) = url.strip_prefix(p) {
            return format!("{mirror}/{rest}");
        }
    }
    url.to_string()
}

/// Имя файла ZIM: `[A-Za-z0-9._-]+\.zim`, без `..` и не начинается с точки.
pub fn valid_zim_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".zim") else {
        return false;
    };
    !stem.is_empty()
        && !stem.starts_with('.')
        && !name.contains("..")
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Имя файла Kiwix `<name>_<YYYY-MM>.zim` → `(name, YYYY-MM)`.
pub fn book_key(file: &str) -> Option<(String, String)> {
    let stem = file.strip_suffix(".zim")?;
    let (name, date) = stem.rsplit_once('_')?;
    let b = date.as_bytes();
    let ok = b.len() == 7
        && b[4] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..].iter().all(u8::is_ascii_digit);
    (ok && !name.is_empty()).then(|| (name.to_string(), date.to_string()))
}
