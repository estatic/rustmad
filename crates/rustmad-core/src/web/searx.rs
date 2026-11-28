//! Клиент SearXNG: `GET /search?q=…&format=json`.

use crate::config::WebCfg;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Длина сниппета, символов.
pub const SNIPPET_CHARS: usize = 300;

/// Одна ссылка из выдачи.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebResult {
    pub title: String,
    pub url: String,
    /// Хост без `www.`.
    pub host: String,
    pub snippet: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SearxError {
    #[error("поиск в сети не ответил вовремя")]
    Timeout,
    #[error("поиск в сети: ошибка HTTP {0}")]
    Http(String),
    #[error("поиск в сети: неверный ответ: {0}")]
    Decode(String),
}

pub struct Searx {
    url: String,
    language: String,
    results: usize,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    results: Vec<Raw>,
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    content: String,
}

impl Searx {
    pub fn new(cfg: &WebCfg) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(cfg.search_timeout_ms))
            .build()
            .expect("reqwest client with static config");
        Self {
            url: format!("{}/search", cfg.searxng_url.trim_end_matches('/')),
            language: cfg.language.trim().to_string(),
            results: cfg.results,
            http,
        }
    }

    /// Ссылки по запросу: только `http(s)`, без повторов адреса, не больше `results`.
    pub async fn search(&self, q: &str) -> Result<Vec<WebResult>, SearxError> {
        let mut query = vec![("q", q), ("format", "json")];
        if !self.language.is_empty() {
            query.push(("language", &self.language));
        }
        let resp = self
            .http
            .get(&self.url)
            .query(&query)
            .send()
            .await
            .map_err(map_err)?;
        if !resp.status().is_success() {
            return Err(SearxError::Http(resp.status().as_u16().to_string()));
        }
        let env: Envelope = resp.json().await.map_err(|e| {
            if e.is_timeout() {
                SearxError::Timeout
            } else {
                SearxError::Decode(e.to_string())
            }
        })?;
        let mut seen = std::collections::HashSet::new();
        Ok(env
            .results
            .into_iter()
            .filter_map(|r| {
                let u = reqwest::Url::parse(&r.url).ok()?;
                if !matches!(u.scheme(), "http" | "https") {
                    return None;
                }
                let host = u.host_str()?.to_ascii_lowercase();
                // Хост без точки — не публичный сайт (сломанный переход поисковика).
                if !host.contains('.') && !host.contains(':') {
                    return None;
                }
                let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
                // Нормализованный адрес: без табов и переводов строк исходной строки.
                let url = u.to_string();
                seen.insert(url.clone()).then(|| WebResult {
                    title: one_line(&r.title),
                    url,
                    host,
                    snippet: one_line(&r.content).chars().take(SNIPPET_CHARS).collect(),
                })
            })
            .take(self.results)
            .collect())
    }
}

fn map_err(e: reqwest::Error) -> SearxError {
    if e.is_timeout() {
        SearxError::Timeout
    } else {
        SearxError::Http(e.to_string())
    }
}

/// Одна строка без лишних пробелов.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
