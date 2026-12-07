//! Поиск в сети (SearXNG) и импорт найденных страниц в библиотеку.
//!
//! Нет `[web] searxng_url` — модуль не создаётся: запросов наружу нет.

pub mod clean;
pub mod fetch;
pub mod import;
pub mod merge;
pub mod prompt;
pub mod searx;
pub mod sets;
pub mod summary;

use crate::config::{ProviderCfg, WebCfg};

/// Состояние поиска в сети для `AppState`.
pub struct Web {
    pub cfg: WebCfg,
    pub searx: searx::Searx,
    pub fetcher: fetch::Fetcher,
    pub sets: sets::SetStore,
    pub summarizer: summary::Summarizer,
    pub imports: import::ImportStore,
    /// Одна подготовка сводки на ссылку: параллельные запросы ждут первый.
    inflight: std::sync::Mutex<InflightMap>,
    /// Предел одновременных загрузок и сводок (публичный путь).
    pub work: tokio::sync::Semaphore,
}

/// Замки подготовки сводки по `(set, n)`.
type InflightMap =
    std::collections::HashMap<(String, usize), std::sync::Arc<tokio::sync::Mutex<()>>>;

/// Одновременных загрузок со сводкой.
pub const MAX_PARALLEL_SUMMARIES: usize = 4;

impl Web {
    /// `net` — `Net::Public` в службе; `Net::AnyForTests` только в тестах.
    pub fn new(cfg: WebCfg, provider: &ProviderCfg, net: fetch::Net) -> Self {
        Self::from_llm(cfg, crate::llm::Llm::new("default", provider.clone()), net)
    }

    /// With the live chat provider (switchable in Operations).
    pub fn from_llm(cfg: WebCfg, llm: std::sync::Arc<crate::llm::Llm>, net: fetch::Net) -> Self {
        Self {
            searx: searx::Searx::new(&cfg),
            fetcher: fetch::Fetcher::new(&cfg, net),
            sets: sets::SetStore::new(std::time::Duration::from_secs(cfg.set_ttl_secs)),
            summarizer: summary::Summarizer::from_llm(llm),
            imports: import::ImportStore::default(),
            inflight: std::sync::Mutex::new(std::collections::HashMap::new()),
            work: tokio::sync::Semaphore::new(MAX_PARALLEL_SUMMARIES),
            cfg,
        }
    }
}

impl Web {
    /// Замок подготовки сводки ссылки `(set, n)`. Свободные замки удаляются.
    pub fn item_lock(&self, set: &str, n: usize) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let mut m = self.inflight.lock().unwrap();
        m.retain(|_, l| std::sync::Arc::strong_count(l) > 1);
        m.entry((set.to_string(), n)).or_default().clone()
    }
}

/// Включён ли поиск в сети: задан адрес SearXNG.
pub fn enabled(cfg: &WebCfg) -> bool {
    !cfg.searxng_url.trim().is_empty()
}
