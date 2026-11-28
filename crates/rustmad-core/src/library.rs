//! Библиотека ZIM через Kiwix: список книг из каталога OPDS v2 и адреса статей.

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;
use std::time::Duration;

/// Книга (ZIM) из каталога Kiwix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Book {
    /// UUID архива.
    pub id: String,
    /// Имя серии (метаданные `Name`).
    pub name: String,
    pub title: String,
    pub summary: String,
    pub language: String,
    pub articles: u64,
    pub updated: String,
    /// Имя книги в путях Kiwix (`/content/<book>/...`).
    pub book: String,
    /// Путь к книге в API rustmad-core.
    pub url: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("kiwix at {url} is unavailable: {msg}")]
    Unavailable { url: String, msg: String },
    #[error("cannot decode kiwix catalog: {0}")]
    Decode(String),
    #[error("invalid library path: {0}")]
    InvalidPath(String),
    #[error("article not found in library")]
    NotFound,
}

/// Статьи больше этого размера читалка не загружает (защита памяти).
pub const MAX_ARTICLE_BYTES: usize = 16 * 1024 * 1024;

/// Сегмент пути: кодируем всё, кроме незарезервированных символов RFC 3986.
pub(crate) const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

const TIMEOUT: Duration = Duration::from_secs(15);

pub struct LibraryService {
    base: String,
    http: reqwest::Client,
}

/// Сколько заглушек-перенаправлений проходится подряд.
const MAX_STUB_HOPS: usize = 3;

impl LibraryService {
    pub fn new(kiwix_url: &str) -> Self {
        // Редиректы Kiwix (статья-редирект, главная книги) — только внутри того же origin.
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            let same_origin = attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() == attempt.url().origin());
            if same_origin && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        });
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(policy)
            .build()
            .expect("reqwest client with static config");
        Self {
            base: kiwix_url.trim_end_matches('/').to_string(),
            http,
        }
    }

    /// Все книги каталога Kiwix.
    pub async fn list(&self) -> Result<Vec<Book>, LibraryError> {
        let url = format!("{}/catalog/v2/entries?count=-1", self.base);
        let unavailable = |msg: String| LibraryError::Unavailable {
            url: self.base.clone(),
            msg,
        };
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| unavailable(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(unavailable(format!("HTTP {}", resp.status())));
        }
        let xml = resp.text().await.map_err(|e| unavailable(e.to_string()))?;
        parse_catalog(&xml)
    }

    /// Адрес статьи в Kiwix. `book` — имя книги, `path` — путь внутри архива (уже декодирован).
    pub fn content_url(&self, book: &str, path: &str) -> Result<String, LibraryError> {
        Ok(format!("{}/content/{}", self.base, book_path(book, path)?))
    }

    /// HTML статьи. Заглушку `<meta http-equiv="refresh">` заменяет целевой статьёй той же
    /// книги (в том же каталоге), не больше `MAX_STUB_HOPS` раз. Возвращает HTML и итоговый
    /// путь. Общий код читалки и перевода.
    pub async fn article_following_stubs(
        &self,
        book: &str,
        path: &str,
    ) -> Result<(String, String), LibraryError> {
        let mut current = path.to_string();
        let mut html = self.article_html(book, &current).await?;
        for _ in 0..MAX_STUB_HOPS {
            let Some(target) = crate::zim_reader::meta_refresh_target(&html) else {
                break;
            };
            let next = match current.rsplit_once('/') {
                Some((dir, _)) => format!("{dir}/{target}"),
                None => target,
            };
            if next == current {
                break;
            }
            match self.article_html(book, &next).await {
                Ok(h) => {
                    html = h;
                    current = next;
                }
                // Цели нет — остаётся сама заглушка.
                Err(LibraryError::NotFound) => break,
                Err(e) => return Err(e),
            }
        }
        Ok((html, current))
    }

    /// HTML статьи из Kiwix. 404 → `NotFound`; сеть, иные коды, слишком большой ответ → `Unavailable`.
    pub async fn article_html(&self, book: &str, path: &str) -> Result<String, LibraryError> {
        let url = self.content_url(book, path)?;
        let unavailable = |msg: String| LibraryError::Unavailable {
            url: self.base.clone(),
            msg,
        };
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| unavailable(e.to_string()))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(LibraryError::NotFound);
        }
        if !resp.status().is_success() {
            return Err(unavailable(format!("HTTP {}", resp.status())));
        }
        if resp
            .content_length()
            .is_some_and(|n| n > MAX_ARTICLE_BYTES as u64)
        {
            return Err(unavailable("article too large".into()));
        }
        let bytes = resp.bytes().await.map_err(|e| unavailable(e.to_string()))?;
        if bytes.len() > MAX_ARTICLE_BYTES {
            return Err(unavailable("article too large".into()));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Путь статьи в API rustmad-core (`/library/<книга>/<путь>`), сегменты закодированы.
pub fn api_path(book: &str, path: &str) -> Result<String, LibraryError> {
    Ok(format!("/library/{}", book_path(book, path)?))
}

/// `<книга>/<сегменты пути>`: имя книги и сегменты проверены, сегменты закодированы заново.
fn book_path(book: &str, path: &str) -> Result<String, LibraryError> {
    if !is_valid_book(book) {
        return Err(LibraryError::InvalidPath(format!("bad book name {book:?}")));
    }
    let mut segments = Vec::new();
    for seg in path.split('/') {
        if seg == "." || seg == ".." || seg.contains('\\') {
            return Err(LibraryError::InvalidPath(format!("bad path {path:?}")));
        }
        segments.push(utf8_percent_encode(seg, SEGMENT).to_string());
    }
    Ok(format!("{book}/{}", segments.join("/")))
}

/// Имя книги: `A-Z a-z 0-9 . _ -`, не `.` и не `..`.
fn is_valid_book(book: &str) -> bool {
    !book.is_empty()
        && book != "."
        && book != ".."
        && book
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Разбирает ленту `/catalog/v2/entries`. Записи без ссылки на контент пропускаются.
pub fn parse_catalog(xml: &str) -> Result<Vec<Book>, LibraryError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| LibraryError::Decode(e.to_string()))?;
    let mut books = Vec::new();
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
        let Some(book) = entry
            .children()
            .filter(|n| n.has_tag_name("link") && n.attribute("type") == Some("text/html"))
            .filter_map(|n| n.attribute("href"))
            .find_map(|href| href.strip_prefix("/content/"))
            .map(|b| b.trim_end_matches('/').to_string())
            .filter(|b| is_valid_book(b))
        else {
            continue;
        };
        let id = text("id");
        books.push(Book {
            id: id.strip_prefix("urn:uuid:").unwrap_or(&id).to_string(),
            name: text("name"),
            title: text("title"),
            summary: text("summary"),
            language: text("language"),
            articles: text("articleCount").parse().unwrap_or(0),
            updated: text("updated"),
            url: format!("/library/{book}/"),
            book,
        });
    }
    Ok(books)
}
