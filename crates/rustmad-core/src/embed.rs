//! Клиент эмбеддингов по OpenAI-совместимому `POST /v1/embeddings`.

use crate::config::ProviderCfg;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

/// Повтор при временных сбоях: транспорт, HTTP 429 и 5xx.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Сколько всего попыток (минимум 1).
    pub max_attempts: u32,
    /// Пауза перед 2-й попыткой; дальше удваивается.
    pub base_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(200),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EmbedError {
    #[error("embedding provider at {url} is unavailable after {attempts} attempt(s): {source}")]
    Unavailable {
        url: String,
        attempts: u32,
        source: reqwest::Error,
    },
    #[error("embedding provider returned HTTP {status} after {attempts} attempt(s): {body}")]
    Status {
        status: u16,
        body: String,
        attempts: u32,
    },
    #[error("cannot decode embedding response: {0}")]
    Decode(String),
}

pub struct Embedder {
    url: String,
    model: String,
    api_key: Option<String>,
    retry: RetryPolicy,
    http: reqwest::Client,
}

const TIMEOUT: Duration = Duration::from_secs(120);

impl Embedder {
    pub fn new(provider: &ProviderCfg, model: &str) -> Self {
        let base = provider.base_url.trim_end_matches('/');
        let url = if base.ends_with("/v1") {
            format!("{base}/embeddings")
        } else {
            format!("{base}/v1/embeddings")
        };
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .expect("reqwest client with static config");
        Self {
            url,
            model: model.to_string(),
            api_key: provider.api_key.clone(),
            retry: RetryPolicy::default(),
            http,
        }
    }

    /// The embedding model name (sync: points are copied only between equal models).
    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Эмбеддинги фрагментов для индекса. Для nomic-embed — префикс `search_document: `.
    pub async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbedError> {
        match task_prefixes(&self.model) {
            Some((doc, _)) => {
                let prefixed: Vec<String> = texts.iter().map(|t| format!("{doc}{t}")).collect();
                self.embed(&prefixed).await
            }
            None => self.embed(texts).await,
        }
    }

    /// Эмбеддинг поискового запроса. Для nomic-embed — префикс `search_query: `.
    pub async fn embed_query(&self, query: &str) -> Result<Vec<f32>, EmbedError> {
        let text = match task_prefixes(&self.model) {
            Some((_, q)) => format!("{q}{query}"),
            None => query.to_string(),
        };
        let mut vectors = self.embed(&[text]).await?;
        vectors
            .pop()
            .ok_or_else(|| EmbedError::Decode("empty embedding response".into()))
    }

    /// Возвращает по вектору на каждый текст, в том же порядке. Текст уходит как есть.
    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbedError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({"model": self.model, "input": texts});
        let max = self.retry.max_attempts.max(1);
        let mut delay = self.retry.base_delay;
        let mut attempt = 1;
        loop {
            match self.try_once(&body, attempt).await {
                Ok(resp) => return decode(resp, texts.len()).await,
                Err(err) if attempt < max && is_transient(&err) => {
                    tokio::time::sleep(delay).await;
                    delay = delay.saturating_mul(2);
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    async fn try_once(
        &self,
        body: &serde_json::Value,
        attempt: u32,
    ) -> Result<reqwest::Response, EmbedError> {
        let mut req = self.http.post(&self.url).json(body);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(|source| EmbedError::Unavailable {
            url: self.url.clone(),
            attempts: attempt,
            source,
        })?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        Err(EmbedError::Status {
            status: status.as_u16(),
            body: resp.text().await.unwrap_or_default(),
            attempts: attempt,
        })
    }
}

/// Префиксы задач (документ, запрос). nomic-embed-text обучен с ними; без них ранжирование хуже.
fn task_prefixes(model: &str) -> Option<(&'static str, &'static str)> {
    model
        .to_ascii_lowercase()
        .contains("nomic-embed")
        .then_some(("search_document: ", "search_query: "))
}

fn is_transient(err: &EmbedError) -> bool {
    match err {
        EmbedError::Unavailable { .. } => true,
        EmbedError::Status { status, .. } => *status == 429 || *status >= 500,
        EmbedError::Decode(_) => false,
    }
}

async fn decode(resp: reqwest::Response, expected: usize) -> Result<Vec<Vec<f32>>, EmbedError> {
    #[derive(Deserialize)]
    struct Item {
        index: usize,
        embedding: Vec<f32>,
    }
    #[derive(Deserialize)]
    struct Body {
        data: Vec<Item>,
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| EmbedError::Decode(e.to_string()))?;
    let body: Body =
        serde_json::from_slice(&bytes).map_err(|e| EmbedError::Decode(e.to_string()))?;
    if body.data.len() != expected {
        return Err(EmbedError::Decode(format!(
            "expected {expected} vectors, got {}",
            body.data.len()
        )));
    }
    let mut out: Vec<Option<Vec<f32>>> = vec![None; expected];
    for item in body.data {
        let slot = out
            .get_mut(item.index)
            .ok_or_else(|| EmbedError::Decode(format!("index {} out of range", item.index)))?;
        if slot.replace(item.embedding).is_some() {
            return Err(EmbedError::Decode(format!(
                "duplicate index {}",
                item.index
            )));
        }
    }
    Ok(out
        .into_iter()
        .map(|v| v.expect("all slots filled"))
        .collect())
}
