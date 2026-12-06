//! Задача E.1: перевод статьи ZIM или страницы вики на целевой язык (`research/04` п.9).
//!
//! Перевод идёт по запросу, выборочно: одна статья — одно действие оператора.
//! Результат хранится в кэше `<dir>/<lang>/<key>.json`. Ключ — хэш адреса источника.
//! Кэш помнит хэш исходного текста: новый текст (новый ZIM) переводится заново.
//! Индекс — отдельная серия на каждую статью с языком в payload (`articles`).

use crate::config::ProviderCfg;
use crate::ingest::{content_hash, ArticleList};
use crate::zim_reader::Article;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

/// Символов текста в одном запросе к модели. Длинная статья идёт частями.
const PIECE_CHARS: usize = 3000;
const LLM_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Translation {
    /// Хэш адреса источника (hex). Имя файла кэша и параметр читалки.
    pub key: String,
    /// Адрес источника: `zim:<book>/<path>` или `wiki:<slug>`.
    pub source: String,
    pub lang: String,
    pub title: String,
    pub text: String,
    pub model: String,
    /// Хэш исходного текста: другой текст — перевод устарел.
    pub source_hash: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TranslateError {
    #[error("{0}")]
    Invalid(String),
    #[error("model: {0}")]
    Llm(String),
    #[error("translation cache: {0}")]
    Cache(String),
}

pub struct Translator {
    llm: std::sync::Arc<crate::llm::Llm>,
    dir: PathBuf,
    http: reqwest::Client,
}

/// Код языка: `en`, `pt-BR`. Он же часть пути кэша — только буквы и дефис.
pub fn is_lang_code(lang: &str) -> bool {
    !lang.is_empty()
        && lang.len() <= 8
        && lang.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        && !lang.starts_with('-')
}

/// Ключ кэша: 64 hex-символа (SHA-256). Иное не становится путём.
pub fn is_key(key: &str) -> bool {
    key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit())
}

/// Ключ кэша для адреса источника.
pub fn cache_key(source: &str) -> String {
    content_hash(source)
}

impl Translator {
    pub fn new(provider: &ProviderCfg, dir: PathBuf) -> Self {
        Self::from_llm(crate::llm::Llm::new("default", provider.clone()), dir)
    }

    /// With the live chat provider (switchable in Operations).
    pub fn from_llm(llm: std::sync::Arc<crate::llm::Llm>, dir: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .timeout(LLM_TIMEOUT)
            .build()
            .expect("reqwest client with static config");
        Self { llm, dir, http }
    }

    fn path(&self, lang: &str, key: &str) -> Option<PathBuf> {
        // Код языка без учёта регистра (M4): `EN` и `en` — один кэш.
        (is_lang_code(lang) && is_key(key)).then(|| {
            self.dir
                .join(lang.to_ascii_lowercase())
                .join(format!("{key}.json"))
        })
    }

    /// Перевод из кэша. Неверный язык или ключ — `None` (путь не строится).
    pub fn cached(&self, lang: &str, key: &str) -> Option<Translation> {
        let raw = std::fs::read(self.path(lang, key)?).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    /// Переводы статей книги ZIM `book` (все языки) из кэша.
    pub fn of_book(&self, book: &str) -> Vec<Translation> {
        let prefix = format!("zim:{book}/");
        let Ok(langs) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        langs
            .flatten()
            .filter_map(|l| std::fs::read_dir(l.path()).ok())
            .flat_map(|d| d.flatten())
            .filter(|f| f.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|f| {
                serde_json::from_slice::<Translation>(&std::fs::read(f.path()).ok()?).ok()
            })
            .filter(|t| t.source.starts_with(&prefix))
            .collect()
    }

    /// Удаляет перевод из кэша.
    pub fn remove(&self, t: &Translation) -> std::io::Result<()> {
        match self.path(&t.lang, &t.key) {
            Some(p) => std::fs::remove_file(p),
            None => Ok(()),
        }
    }

    /// Переводит заголовок и текст. Второй элемент — `true`, если перевод из кэша.
    pub async fn translate(
        &self,
        source: &str,
        title: &str,
        text: &str,
        lang: &str,
    ) -> Result<(Translation, bool), TranslateError> {
        if !is_lang_code(lang) {
            return Err(TranslateError::Invalid(
                "target_lang must be a language code like en or de".into(),
            ));
        }
        if text.trim().is_empty() {
            return Err(TranslateError::Invalid("source text is empty".into()));
        }
        let lang = &lang.to_ascii_lowercase();
        let key = cache_key(source);
        let source_hash = content_hash(&format!("{title}\n{text}"));
        if let Some(t) = self.cached(lang, &key) {
            if t.source_hash == source_hash {
                return Ok((t, true));
            }
        }
        // Заголовок — первой строкой `# …` вместе с первой частью: отдельно короткий
        // заголовок модель принимает за вопрос и отвечает на него.
        let p = self.llm.current();
        let mut title_tr = title.to_string();
        let mut parts = Vec::new();
        for (i, piece) in pieces(text, PIECE_CHARS).into_iter().enumerate() {
            if i > 0 {
                parts.push(self.ask(&p, &piece, lang).await?);
                continue;
            }
            let reply = self.ask(&p, &format!("# {title}\n\n{piece}"), lang).await?;
            let (heading, body) = split_heading(&reply);
            if let Some(h) = heading {
                title_tr = h;
            }
            if body.is_empty() {
                return Err(TranslateError::Llm("empty translation".into()));
            }
            parts.push(body);
        }
        let t = Translation {
            key: key.clone(),
            source: source.to_string(),
            lang: lang.to_string(),
            title: title_tr,
            text: parts.join("\n\n"),
            model: p.model.clone(),
            source_hash,
        };
        self.store(&t)?;
        Ok((t, false))
    }

    /// Атомарная запись: временный файл, затем `rename`.
    fn store(&self, t: &Translation) -> Result<(), TranslateError> {
        let path = self
            .path(&t.lang, &t.key)
            .ok_or_else(|| TranslateError::Invalid("bad cache key".into()))?;
        let err = |e: std::io::Error| TranslateError::Cache(e.to_string());
        std::fs::create_dir_all(path.parent().expect("cache path has a parent")).map_err(err)?;
        // Своё имя временного файла (M5): две записи одного ключа не мешают друг другу.
        let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4().simple()));
        let body =
            serde_json::to_vec_pretty(t).map_err(|e| TranslateError::Cache(e.to_string()))?;
        std::fs::write(&tmp, body).map_err(err)?;
        std::fs::rename(&tmp, &path).map_err(err)
    }

    async fn ask(&self, p: &ProviderCfg, text: &str, lang: &str) -> Result<String, TranslateError> {
        let system = format!(
            "Ты переводчик. Переведи текст пользователя на язык с кодом «{lang}». \
             Сохрани смысл, термины, числа и деление на абзацы. \
             Строку заголовка «# …» переведи и оставь первой строкой с «# ». \
             Строки «## …», «### …» — заголовки разделов: переведи их и сохрани знаки «#». \
             Выведи только перевод, без пояснений и без кавычек. /no_think"
        );
        let body = json!({
            "model": p.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": text},
            ],
            "temperature": 0.2,
            "stream": false,
        });
        let mut r = self
            .http
            .post(crate::config::llm_url(&p.base_url))
            .json(&body);
        if let Some(k) = &p.api_key {
            r = r.bearer_auth(k);
        }
        let resp = r
            .send()
            .await
            .map_err(|e| TranslateError::Llm(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(TranslateError::Llm(format!("HTTP {}", resp.status())));
        }
        let v: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| TranslateError::Llm(e.without_url().to_string()))?;
        let content = v["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| TranslateError::Llm("reply has no message content".into()))?;
        let out = strip_think(content).trim().to_string();
        if out.is_empty() {
            return Err(TranslateError::Llm("empty translation".into()));
        }
        Ok(out)
    }
}

/// Первая строка `# …` ответа — заголовок; остальное — текст. Нет такой строки —
/// заголовка нет (остаётся исходный), весь ответ — текст.
fn split_heading(reply: &str) -> (Option<String>, String) {
    let reply = reply.trim();
    let (first, rest) = reply.split_once('\n').unwrap_or((reply, ""));
    match first.trim().strip_prefix("# ") {
        Some(h) if !h.trim().is_empty() => (Some(h.trim().to_string()), rest.trim().to_string()),
        _ => (None, reply.to_string()),
    }
}

/// Убирает рассуждение модели `<think>…</think>`.
pub(crate) fn strip_think(s: &str) -> &str {
    match s.find("</think>") {
        Some(end) => &s[end + "</think>".len()..],
        None => s,
    }
}

/// Делит текст на части по абзацам, каждая не длиннее `max` символов.
/// Абзац длиннее `max` режется по границе символа.
fn pieces(text: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for para in text.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
        let mut rest: Vec<char> = para.chars().collect();
        while rest.len() > max {
            let head: String = rest.drain(..max).collect();
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(head);
        }
        let para: String = rest.into_iter().collect();
        if !cur.is_empty() && cur.chars().count() + 1 + para.chars().count() > max {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(&para);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Строка заголовка раздела `## …` (2–6 знаков `#` и пробел) → (уровень, текст).
pub fn heading_line(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    let text = line[hashes..].strip_prefix(' ')?.trim();
    ((2..=6).contains(&hashes) && !text.is_empty()).then_some((hashes as u8, text))
}

/// Адрес источника: `zim:<book>/<path>` или `wiki:<slug>`.
pub fn zim_source(book: &str, path: &str) -> String {
    format!("zim:{book}/{path}")
}

pub fn wiki_source(slug: &str) -> String {
    format!("wiki:{slug}")
}

/// Ссылка читалки на оригинал перевода.
pub fn source_href(source: &str) -> Option<String> {
    if let Some(rest) = source.strip_prefix("zim:") {
        let (book, path) = rest.split_once('/')?;
        return Some(crate::ui::reader_href(book, path));
    }
    let slug = source.strip_prefix("wiki:")?;
    Some(format!(
        "/reader/wiki?page={}",
        percent_encoding::utf8_percent_encode(slug, crate::library::SEGMENT)
    ))
}

/// Адрес перевода в читалке.
pub fn reader_url(t: &Translation) -> String {
    format!("/reader/translation?lang={}&key={}", t.lang, t.key)
}

/// Перевод как источник для индекса. Серия своя у каждой статьи и языка:
/// очистка серии после переиндексации не трогает другие переводы.
pub fn articles(t: &Translation) -> ArticleList {
    // Значки заголовков (`## `) — разметка читалки, в индекс идёт только текст.
    let text = t
        .text
        .split('\n')
        .map(|l| heading_line(l.trim()).map_or(l, |(_, h)| h))
        .collect::<Vec<_>>()
        .join("\n");
    let article = Article {
        id: 0,
        title: t.title.clone(),
        url: reader_url(t),
        text,
    };
    ArticleList::new(&format!("translation:{}:{}", t.lang, t.key), vec![article]).with_lang(&t.lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_keep_paragraphs_and_limit() {
        let p = pieces("aaa\n\nbbb\nccc", 7);
        assert_eq!(p, vec!["aaa\nbbb", "ccc"]);
        let long = "я".repeat(10);
        assert_eq!(pieces(&long, 4), vec!["яяяя", "яяяя", "яя"]);
    }

    #[test]
    fn lang_code_and_key_guard_paths() {
        assert!(is_lang_code("en") && is_lang_code("pt-BR"));
        assert!(!is_lang_code("../x") && !is_lang_code("") && !is_lang_code("-en"));
        assert!(!is_key("../../etc/passwd") && is_key(&cache_key("zim:a/b")));
    }
}
