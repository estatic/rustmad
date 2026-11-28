//! v3 G.2: чистый текст загруженных документов — Markdown, HTML, PDF.
//!
//! Текст хранится только в индексе (фрагменты) и в исходном файле. Читалка
//! (`/reader/file`) извлекает его из файла заново.

use crate::files::FileKind;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum DocError {
    #[error("в PDF нет текста (скан без текстового слоя?)")]
    NoText,
    #[error("тип файла не документ")]
    Unsupported,
    #[error("cannot read document: {0}")]
    Read(String),
}

/// Заголовок и текст документа. Пустой текст — `NoText`.
pub fn doc_text(path: &Path, kind: FileKind) -> Result<(String, String), DocError> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let read = || std::fs::read_to_string(path).map_err(|e| DocError::Read(e.to_string()));
    let (title, text) = match kind {
        FileKind::Markdown => {
            let (title, text) = markdown_text(&read()?);
            (title.unwrap_or(stem), text)
        }
        FileKind::Html => {
            let html = read()?;
            let title = crate::zim_reader::html_title(&html).unwrap_or(stem);
            (title, crate::zim_reader::article_text(&html))
        }
        FileKind::Pdf => {
            let bytes = std::fs::read(path).map_err(|e| DocError::Read(e.to_string()))?;
            let text = pdf_extract::extract_text_from_mem(&bytes)
                .map_err(|e| DocError::Read(e.to_string()))?;
            (stem, normalize(&text))
        }
        _ => return Err(DocError::Unsupported),
    };
    if text.trim().is_empty() {
        return Err(DocError::NoText);
    }
    Ok((title, text))
}

/// Строки без лишних пробелов; пустые строки схлопываются.
fn normalize(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Markdown → (первый заголовок `# `, текст без разметки). Код остаётся текстом.
fn markdown_text(md: &str) -> (Option<String>, String) {
    let mut title = None;
    let mut out = Vec::new();
    for line in md.lines() {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            continue;
        }
        let mut t = t.trim_start_matches('>').trim();
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if hashes > 0 && t[hashes..].starts_with(' ') {
            t = t[hashes..].trim();
            if hashes == 1 && title.is_none() {
                title = Some(inline(t));
                continue;
            }
        }
        for marker in ["- ", "* ", "+ "] {
            if let Some(rest) = t.strip_prefix(marker) {
                t = rest;
            }
        }
        if let Some(i) = t.find(". ") {
            if i > 0 && t[..i].chars().all(|c| c.is_ascii_digit()) {
                t = &t[i + 2..];
            }
        }
        let t = inline(t);
        if !t.is_empty() {
            out.push(t);
        }
    }
    (title, out.join("\n"))
}

/// Ссылки и картинки `[t](u)` / `![t](u)` → `t`; `*` и `` ` `` убираются (`_` — нет: имена).
fn inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '!' && chars.get(i + 1) == Some(&'[') {
            i += 1;
            continue;
        }
        if c == '[' {
            if let Some(close) = chars[i..].iter().position(|&x| x == ']').map(|p| p + i) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close..]
                        .iter()
                        .position(|&x| x == ')')
                        .map(|p| p + close)
                    {
                        out.extend(&chars[i + 1..close]);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        if matches!(c, '*' | '`') {
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
