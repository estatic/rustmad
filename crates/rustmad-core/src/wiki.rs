//! Прокси `/wiki/*` → Sausagewiki. Sausagewiki работает за любым путём:
//! ссылки у него относительные, поэтому путь и запрос пересылаются как есть.

use axum::body::Bytes;
use axum::http::{header, HeaderMap, HeaderName, Method, StatusCode};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use std::time::Duration;

/// Заголовки запроса, которые уходят в вики. `Authorization`, `Cookie` и
/// `X-Identity` (Sausagewiki может ему доверять) не пересылаются.
const REQUEST_HEADERS: [HeaderName; 3] = [
    header::CONTENT_TYPE,
    header::ACCEPT,
    header::ACCEPT_LANGUAGE,
];

/// Заголовки ответа, которые возвращаются клиенту.
const RESPONSE_HEADERS: [HeaderName; 5] = [
    header::CONTENT_TYPE,
    header::LOCATION,
    header::CACHE_CONTROL,
    header::ETAG,
    header::LAST_MODIFIED,
];

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum WikiError {
    #[error("method {0} is not allowed")]
    Method(Method),
    #[error("invalid wiki path {0:?}")]
    InvalidPath(String),
    #[error("sausagewiki at {url} is unavailable: {msg}")]
    Unavailable { url: String, msg: String },
    #[error("wiki page not found")]
    NotFound,
    /// Разметка не та, что ждём: импорт останавливается, индекс не трогается.
    #[error("unexpected sausagewiki markup: {0}")]
    Unexpected(String),
}

/// Ответ вики: код, отобранные заголовки, тело.
pub struct WikiResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

pub struct WikiProxy {
    base: String,
    http: reqwest::Client,
}

impl WikiProxy {
    pub fn new(wiki_url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client with static config");
        Self {
            base: wiki_url.trim_end_matches('/').to_string(),
            http,
        }
    }

    /// Пересылает запрос. `path` — путь после `/wiki` в закодированном виде (начинается с `/`).
    pub async fn forward(
        &self,
        method: Method,
        path: &str,
        query: Option<&str>,
        headers: &HeaderMap,
        body: Bytes,
    ) -> Result<WikiResponse, WikiError> {
        if ![Method::GET, Method::HEAD, Method::POST, Method::PUT].contains(&method) {
            return Err(WikiError::Method(method));
        }
        let has_dot_segment = path.split('/').any(|seg| {
            let decoded = percent_decode_str(seg).decode_utf8_lossy();
            decoded == "." || decoded == ".." || decoded.contains('/') || decoded.contains('\\')
        });
        if !path.starts_with('/') || has_dot_segment {
            return Err(WikiError::InvalidPath(path.to_string()));
        }

        let mut url = format!("{}{path}", self.base);
        if let Some(q) = query {
            url.push('?');
            url.push_str(q);
        }
        let mut req = self.http.request(method, &url).body(body);
        for name in &REQUEST_HEADERS {
            if let Some(v) = headers.get(name) {
                req = req.header(name, v);
            }
        }
        let resp = req.send().await.map_err(|e| WikiError::Unavailable {
            url: self.base.clone(),
            msg: e.to_string(),
        })?;

        let status = resp.status();
        let mut out = HeaderMap::new();
        for name in &RESPONSE_HEADERS {
            if let Some(v) = resp.headers().get(name) {
                out.insert(name, v.clone());
            }
        }
        let body = resp.bytes().await.map_err(|e| WikiError::Unavailable {
            url: self.base.clone(),
            msg: e.to_string(),
        })?;
        Ok(WikiResponse {
            status,
            headers: out,
            body,
        })
    }
}

/// Страница вики: slug (как в ссылке Sausagewiki), заголовок и исходный markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiPage {
    pub slug: String,
    pub title: String,
    pub body: String,
}

/// Читает страницы Sausagewiki по HTTP: список из `/_sitemap`, текст — из
/// `<textarea name=body>` страницы статьи (исходный markdown).
pub struct WikiReader {
    base: String,
    http: reqwest::Client,
}

impl WikiReader {
    pub fn new(wiki_url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client with static config");
        Self {
            base: wiki_url.trim_end_matches('/').to_string(),
            http,
        }
    }

    /// Все страницы вики. Служебные ссылки (`_…`, `.`) и ссылки не вида `slug` пропускаются.
    /// Незнакомая разметка или пустой список — ошибка: пустой снимок стёр бы индекс.
    pub async fn pages(&self) -> Result<Vec<WikiPage>, WikiError> {
        let sitemap = self.get("_sitemap").await?;
        let links = parse_sitemap(&sitemap)?;
        if links.is_empty() {
            return Err(WikiError::Unexpected("sitemap lists no articles".into()));
        }
        let mut pages = Vec::new();
        for (slug, title) in links {
            let html = self.get(&slug).await?;
            let body = parse_body(&html)
                .ok_or_else(|| WikiError::Unexpected(format!("no article body on {slug:?}")))?;
            pages.push(WikiPage { body, slug, title });
        }
        Ok(pages)
    }

    /// GET `<base>/<slug>`: slug — ровно один сегмент пути, кодируется заново.
    async fn get(&self, rel: &str) -> Result<String, WikiError> {
        let unavailable = |msg: String| WikiError::Unavailable {
            url: self.base.clone(),
            msg,
        };
        let decoded = percent_decode_str(rel).decode_utf8_lossy().into_owned();
        let mut url = reqwest::Url::parse(&self.base).map_err(|e| unavailable(e.to_string()))?;
        url.path_segments_mut()
            .map_err(|_| unavailable("base url cannot have a path".into()))?
            .pop_if_empty()
            .push(&decoded);
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| unavailable(e.to_string()))?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(WikiError::NotFound);
        }
        if !resp.status().is_success() {
            return Err(unavailable(format!("HTTP {} for {rel}", resp.status())));
        }
        resp.text().await.map_err(|e| unavailable(e.to_string()))
    }

    /// Отрисованная статья (`.rendered article`) и её заголовок. `slug` — имя страницы
    /// (уже декодировано): один сегмент, не служебный (`_…`, `.`), без `/ \ ? #`.
    pub async fn page(&self, slug: &str) -> Result<WikiArticle, WikiError> {
        if !is_page_slug(slug) {
            return Err(WikiError::InvalidPath(slug.to_string()));
        }
        let encoded = utf8_percent_encode(slug, NON_ALPHANUMERIC).to_string();
        let html = self.get(&encoded).await?;
        parse_rendered(&html)
            .ok_or_else(|| WikiError::Unexpected(format!("no rendered article on {slug:?}")))
    }
}

/// Отрисованная страница вики: заголовок и HTML тела статьи (как отдала Sausagewiki).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiArticle {
    pub title: String,
    pub html: String,
}

/// Имя страницы для чтения: не пустое, не служебное, ровно один сегмент.
pub fn is_page_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('_')
        && !slug.starts_with('.')
        && !slug.contains(['/', '\\', '?', '#'])
        && !slug.chars().any(char::is_control)
}

/// Заголовок (`.rendered h1`, иначе `<title>`) и HTML `.rendered article`.
fn parse_rendered(html: &str) -> Option<WikiArticle> {
    let doc = scraper::Html::parse_document(html);
    let article = scraper::Selector::parse(".rendered article").expect("static selector");
    let h1 = scraper::Selector::parse(".rendered h1").expect("static selector");
    let body = doc.select(&article).next()?.inner_html();
    let squash = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = doc
        .select(&h1)
        .next()
        .map(|h| squash(h.text().collect()))
        .filter(|t| !t.is_empty())
        .or_else(|| crate::zim_reader::html_title(html))
        .unwrap_or_default();
    Some(WikiArticle { title, html: body })
}

/// (slug, заголовок) из `/_sitemap`. Нет списка `ul.dense` — разметка незнакомая.
fn parse_sitemap(html: &str) -> Result<Vec<(String, String)>, WikiError> {
    let doc = scraper::Html::parse_document(html);
    let list = scraper::Selector::parse("ul.dense").expect("static selector");
    if doc.select(&list).next().is_none() {
        return Err(WikiError::Unexpected("sitemap has no article list".into()));
    }
    let sel = scraper::Selector::parse("ul.dense li a[href]").expect("static selector");
    Ok(doc
        .select(&sel)
        .filter_map(|a| {
            let href = a.value().attr("href")?.to_string();
            let decoded = percent_decode_str(&href).decode_utf8_lossy().into_owned();
            if decoded.contains(['/', '\\', '?', '#']) || decoded == "." || decoded == ".." {
                return None;
            }
            // `_...` — служебные страницы Sausagewiki (`_new`, `_sitemap`, …), `.` — главная.
            let ok = !href.is_empty()
                && !href.starts_with('_')
                && !href.starts_with('.')
                && !href.contains('/')
                && !href.contains(':')
                && !href.contains('\\')
                && href != "."
                && href != "..";
            ok.then(|| (href, a.text().collect::<String>().trim().to_string()))
        })
        .collect())
}

/// Исходный markdown статьи из `<textarea name=body>`. Нет поля — `None` (пустое тело допустимо).
fn parse_body(html: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(html);
    let sel = scraper::Selector::parse("textarea[name=body]").expect("static selector");
    doc.select(&sel).next().map(|t| t.text().collect())
}
