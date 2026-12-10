//! Поиск: эмбеддинг запроса → Qdrant → результаты со ссылками.
//! Гибридная коллекция (B.6): смысл (`dense`) + слова (`bm25`), слияние RRF.

use crate::embed::{EmbedError, Embedder};
use crate::qdrant::{is_valid_collection_name, QdrantError, Schema};
use crate::store::Store;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

pub const DEFAULT_COLLECTION: &str = "library";
pub const DEFAULT_TOP_K: u64 = 5;
pub const MAX_TOP_K: u64 = 50;

/// Which sources a search may return. `Public` — ZIM archives and the wiki only;
/// uploaded files (documents, transcripts, web imports) are private.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Public,
}

impl std::str::FromStr for Scope {
    type Err = SearchError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "all" => Ok(Scope::All),
            "public" => Ok(Scope::Public),
            _ => Err(SearchError::InvalidParams(
                "scope must be all or public".into(),
            )),
        }
    }
}

/// Public scope asks the store for this many times more hits, then filters.
const PUBLIC_OVERSAMPLE: u64 = 5;

/// A source series is public: a ZIM archive (its name has no `:`, or `uuid:<id>`),
/// the wiki, or a translation of one of them. Anything else (`file:…`) is private.
pub fn is_public_source(series: &str) -> bool {
    if series.is_empty() {
        return false;
    }
    if let Some(rest) = series.strip_prefix("translation:") {
        let key = rest.split_once(':').map_or("", |(_, k)| k);
        return key.starts_with("zim:") || key.starts_with("wiki:");
    }
    series == "wiki" || series.starts_with("uuid:") || !series.contains(':')
}
pub const SNIPPET_CHARS: usize = 300;
/// Кандидатов на каждый список гибридного поиска (не меньше).
pub const MIN_PREFETCH: u64 = 20;
/// Кандидатов для точного косинуса в [`SearchService::nearest`].
pub const NEAREST_CANDIDATES: u64 = 3;

/// Косинусное сходство; нулевой вектор — 0.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchHit {
    pub score: f32,
    pub title: String,
    pub source: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("{0}")]
    InvalidParams(String),
    #[error("collection {0} not found")]
    CollectionNotFound(String),
    #[error(transparent)]
    Embed(#[from] EmbedError),
    #[error(transparent)]
    Qdrant(#[from] QdrantError),
}

pub struct SearchService {
    store: Arc<Store>,
    embedder: Embedder,
    /// Схема коллекции не меняется без пере-создания: читаем один раз.
    schemas: Mutex<HashMap<String, Schema>>,
}

impl SearchService {
    pub fn new(store: impl Into<Arc<Store>>, embedder: Embedder) -> Self {
        Self {
            store: store.into(),
            embedder,
            schemas: Mutex::new(HashMap::new()),
        }
    }

    /// Схема коллекции. Нет ответа о схеме (404) — старая схема: запрос сам скажет,
    /// есть ли коллекция. Кэшируется только прочитанная схема.
    async fn schema(&self, collection: &str) -> Result<Schema, QdrantError> {
        if let Some(s) = self.schemas.lock().unwrap().get(collection) {
            return Ok(*s);
        }
        match self.store.collection_schema(collection).await {
            Ok(s) => {
                self.schemas
                    .lock()
                    .unwrap()
                    .insert(collection.to_string(), s);
                Ok(s)
            }
            Err(QdrantError::Status { status: 404, .. }) => Ok(Schema::Dense),
            Err(e) => Err(e),
        }
    }

    /// Ближайшая точка коллекции по смысловому вектору; счёт — точный косинус.
    /// Кандидаты — поиском по квантованным векторам в RAM (без `rescore`: он читает
    /// с диска много полных векторов); косинус — по полным векторам только
    /// [`NEAREST_CANDIDATES`] кандидатов. Нет коллекции — `None`.
    pub async fn nearest(
        &self,
        collection: &str,
        vector: Vec<f32>,
    ) -> Result<Option<crate::qdrant::Hit>, QdrantError> {
        Ok(self
            .nearest_candidates(collection, vector)
            .await?
            .into_iter()
            .max_by(|a, b| a.score.total_cmp(&b.score)))
    }

    /// Кандидаты [`Self::nearest`] с точным косинусом и payload (текст фрагмента).
    pub async fn nearest_candidates(
        &self,
        collection: &str,
        vector: Vec<f32>,
    ) -> Result<Vec<crate::qdrant::Hit>, QdrantError> {
        let using = match self.schema(collection).await? {
            Schema::Dense => None,
            Schema::Hybrid => Some(crate::qdrant::DENSE),
        };
        let candidates = match self
            .store
            .search_using(collection, vector.clone(), using, NEAREST_CANDIDATES, false)
            .await
        {
            Ok(h) => h,
            Err(QdrantError::Status { status: 404, .. }) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let ids: Vec<_> = candidates.into_iter().map(|h| h.id).collect();
        let points = self.store.get_vectors(collection, &ids, using).await?;
        Ok(points
            .into_iter()
            .map(|(id, v, payload)| crate::qdrant::Hit {
                id,
                score: cosine(&vector, &v),
                payload,
            })
            .collect())
    }

    pub fn embedder(&self) -> &Embedder {
        &self.embedder
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub async fn search(
        &self,
        query: &str,
        top_k: u64,
        collection: &str,
    ) -> Result<Vec<SearchHit>, SearchError> {
        self.search_scoped(query, top_k, collection, Scope::All)
            .await
    }

    /// Search limited to a scope. The filter runs here, not in the caller.
    pub async fn search_scoped(
        &self,
        query: &str,
        top_k: u64,
        collection: &str,
        scope: Scope,
    ) -> Result<Vec<SearchHit>, SearchError> {
        if scope == Scope::All || !(1..=MAX_TOP_K).contains(&top_k) {
            return self.search_all(query, top_k, collection).await;
        }
        let wide = (top_k * PUBLIC_OVERSAMPLE).min(MAX_TOP_K);
        let mut hits = self.search_all(query, wide, collection).await?;
        hits.retain(|h| is_public_source(&h.source));
        hits.truncate(top_k as usize);
        Ok(hits)
    }

    async fn search_all(
        &self,
        query: &str,
        top_k: u64,
        collection: &str,
    ) -> Result<Vec<SearchHit>, SearchError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(SearchError::InvalidParams(
                "query q must not be empty".into(),
            ));
        }
        if !(1..=MAX_TOP_K).contains(&top_k) {
            return Err(SearchError::InvalidParams(format!(
                "top_k must be 1..={MAX_TOP_K}"
            )));
        }
        if !is_valid_collection_name(collection) {
            return Err(SearchError::InvalidParams(format!(
                "invalid collection name {collection:?}"
            )));
        }

        let vector = self.embedder.embed_query(query).await?;
        let result = match self.schema(collection).await? {
            Schema::Dense => self.store.search(collection, vector, top_k).await,
            Schema::Hybrid => {
                let sparse = crate::lexical::query_vector(query);
                // RRF Qdrant (k = 2): первое место в каждом списке даёт 1/2.
                // Счёт делим на число списков × 1/2 — получаем 0..1.
                let lists = if sparse.is_empty() { 1.0 } else { 2.0 };
                let prefetch = (top_k * 4).max(MIN_PREFETCH);
                self.store
                    .search_hybrid(collection, vector, sparse, query, top_k, prefetch)
                    .await
                    .map(|hits| {
                        hits.into_iter()
                            .map(|mut h| {
                                h.score = (h.score * 2.0 / lists).min(1.0);
                                h
                            })
                            .collect()
                    })
            }
        };
        let hits = match result {
            Err(QdrantError::Status { status: 404, .. }) => {
                return Err(SearchError::CollectionNotFound(collection.to_string()))
            }
            other => other?,
        };

        Ok(hits
            .into_iter()
            .map(|h| {
                // Показываем первый источник; остальные — в payload (`sources`).
                let first = &h.payload["sources"][0];
                let field = |k: &str| first[k].as_str().unwrap_or_default().to_string();
                SearchHit {
                    score: h.score,
                    title: field("title"),
                    source: field("series"),
                    url: field("url"),
                    snippet: snippet(h.payload["text"].as_str().unwrap_or_default()),
                }
            })
            .collect())
    }
}

/// Первые `SNIPPET_CHARS` символов; при обрезке — многоточие.
fn snippet(text: &str) -> String {
    match text.char_indices().nth(SNIPPET_CHARS) {
        None => text.to_string(),
        Some((cut, _)) => format!("{}…", text[..cut].trim_end()),
    }
}
