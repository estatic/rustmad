//! Клиент Qdrant поверх HTTP REST API (Qdrant ≥ 1.10, Query API).

pub use crate::embed::RetryPolicy;
use crate::lexical::SparseVector;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{json, Value};
use std::time::Duration;

/// Идентификатор точки: Qdrant принимает целое без знака или UUID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PointId {
    Num(u64),
    Uuid(String),
}

/// Имя смыслового (плотного) вектора в гибридной коллекции.
pub const DENSE: &str = "dense";
/// Имя разреженного (BM25) вектора в гибридной коллекции.
pub const BM25: &str = "bm25";

/// Схема коллекции: только смысловой вектор (v1) или смысловой + BM25 (B.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    Dense,
    Hybrid,
}

/// Точка. С `sparse` уходит с именованными векторами (`dense` + `bm25`).
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub id: PointId,
    pub vector: Vec<f32>,
    pub payload: Value,
    pub sparse: Option<SparseVector>,
}

impl Serialize for Point {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let vector = match &self.sparse {
            None => json!(self.vector),
            Some(sp) => json!({ DENSE: self.vector, BM25: sp }),
        };
        json!({"id": self.id, "vector": vector, "payload": self.payload}).serialize(s)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Hit {
    pub id: PointId,
    pub score: f32,
    #[serde(default)]
    pub payload: Value,
}

/// Точка без вектора: id и payload (ответы retrieve и scroll).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StoredPoint {
    pub id: PointId,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, thiserror::Error)]
pub enum QdrantError {
    #[error("qdrant at {url} is unavailable: {source}")]
    Unavailable { url: String, source: reqwest::Error },
    #[error("qdrant returned HTTP {status}: {body}")]
    Status { status: u16, body: String },
    #[error("collection {collection} has vector size {actual}, expected {expected}")]
    DimMismatch {
        collection: String,
        expected: u64,
        actual: u64,
    },
    #[error("cannot decode qdrant response: {0}")]
    Decode(String),
    #[error("invalid collection name {0:?}: use 1-255 chars of A-Z a-z 0-9 _ -")]
    InvalidName(String),
    #[error("index migration in progress")]
    Migrating,
    #[error("index i/o: {0}")]
    Io(String),
}

pub struct QdrantClient {
    base: String,
    http: reqwest::Client,
    retry: RetryPolicy,
}

const TIMEOUT: Duration = Duration::from_secs(30);

impl QdrantClient {
    pub fn new(url: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .expect("reqwest client with static config");
        Self {
            base: url.trim_end_matches('/').to_string(),
            http,
            retry: RetryPolicy::default(),
        }
    }

    /// Повтор при транспортной ошибке, HTTP 429 и 5xx. Все запросы клиента идемпотентны.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Создаёт гибридную коллекцию (`dense` Cosine + `bm25` с IDF), если её нет.
    /// Существующую принимает в её схеме; другую размерность отвергает.
    pub async fn ensure_collection(&self, name: &str, dim: u64) -> Result<Schema, QdrantError> {
        let url = self.collection_url(name)?;
        let resp = self.send(self.http.get(&url)).await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            // Память: векторы и индекс bm25 — на диске, в RAM — бинарное
            // квантование (2 бита). Проверено 2026-11-25 на 8,4 млн точек:
            // RAM 6,7 → 2,4 ГБ. Сегменты ≤ 2 млн точек — короче перестройки.
            let body = json!({
                "vectors": {DENSE: {"size": dim, "distance": "Cosine", "on_disk": true}},
                "sparse_vectors": {BM25: {"modifier": "idf", "index": {"on_disk": true}}},
                "quantization_config": {"binary": {"encoding": "two_bits", "always_ram": true}},
                "optimizers_config": {"max_segment_size": 2_000_000}
            });
            let resp = self.send(self.http.put(&url).json(&body)).await?;
            check(resp).await?;
            return Ok(Schema::Hybrid);
        }
        let info: Value = decode(check(resp).await?).await?;
        let (schema, actual) = schema_of(name, &info)?;
        if actual != dim {
            return Err(QdrantError::DimMismatch {
                collection: name.to_string(),
                expected: dim,
                actual,
            });
        }
        Ok(schema)
    }

    /// Схема существующей коллекции. Нет коллекции — `Status { status: 404 }`.
    pub async fn collection_schema(&self, name: &str) -> Result<Schema, QdrantError> {
        let resp = self.send(self.http.get(self.collection_url(name)?)).await?;
        let info: Value = decode(check(resp).await?).await?;
        Ok(schema_of(name, &info)?.0)
    }

    pub async fn delete_collection(&self, name: &str) -> Result<(), QdrantError> {
        let resp = self
            .send(self.http.delete(self.collection_url(name)?))
            .await?;
        check(resp).await?;
        Ok(())
    }

    /// Записывает точки и ждёт применения (`wait=true`).
    pub async fn upsert(&self, name: &str, points: Vec<Point>) -> Result<(), QdrantError> {
        let url = format!("{}/points?wait=true", self.collection_url(name)?);
        let resp = self
            .send(self.http.put(&url).json(&json!({ "points": points })))
            .await?;
        check(resp).await?;
        Ok(())
    }

    /// Ищет `top_k` ближайших точек. `filter` — фильтр Qdrant в JSON.
    pub async fn search(
        &self,
        name: &str,
        vector: Vec<f32>,
        top_k: u64,
        filter: Option<Value>,
    ) -> Result<Vec<Hit>, QdrantError> {
        let mut body = json!({"query": vector, "limit": top_k, "with_payload": true});
        if let Some(filter) = filter {
            body["filter"] = filter;
        }
        let url = format!("{}/points/query", self.collection_url(name)?);
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        query_points(resp).await
    }

    /// Ближайшие точки по смысловому вектору. `using` — имя вектора (гибридная
    /// схема). `rescore: false` — счёт по квантованным векторам в RAM, без чтения
    /// полных векторов с диска (приблизительный).
    pub async fn search_using(
        &self,
        name: &str,
        vector: Vec<f32>,
        using: Option<&str>,
        top_k: u64,
        rescore: bool,
    ) -> Result<Vec<Hit>, QdrantError> {
        let mut body = json!({"query": vector, "limit": top_k, "with_payload": false});
        if let Some(u) = using {
            body["using"] = json!(u);
        }
        body["params"] = json!({"quantization": {"rescore": rescore}});
        let url = format!("{}/points/query", self.collection_url(name)?);
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        query_points(resp).await
    }

    /// Точки по id с payload и полным вектором (`using` — имя вектора гибридной схемы).
    pub async fn get_vectors(
        &self,
        name: &str,
        ids: &[PointId],
        using: Option<&str>,
    ) -> Result<Vec<(PointId, Vec<f32>, Value)>, QdrantError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/points", self.collection_url(name)?);
        let with_vector = match using {
            Some(u) => json!([u]),
            None => json!(true),
        };
        let body = json!({"ids": ids, "with_payload": true, "with_vector": with_vector});
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        #[derive(Deserialize)]
        struct P {
            id: PointId,
            #[serde(default)]
            payload: Value,
            #[serde(default)]
            vector: Value,
        }
        #[derive(Deserialize)]
        struct Envelope {
            result: Vec<P>,
        }
        let env: Envelope = decode(check(resp).await?).await?;
        Ok(env
            .result
            .into_iter()
            .filter_map(|p| {
                let v = match using {
                    Some(u) => &p.vector[u],
                    None => &p.vector,
                };
                let v: Vec<f32> = serde_json::from_value(v.clone()).ok()?;
                Some((p.id, v, p.payload))
            })
            .collect())
    }

    /// Гибридный поиск: `prefetch` по `dense` и `bm25`, слияние RRF.
    /// Пустой разреженный запрос (одни служебные слова) — только `dense`.
    pub async fn search_hybrid(
        &self,
        name: &str,
        dense: Vec<f32>,
        sparse: SparseVector,
        top_k: u64,
        prefetch: u64,
    ) -> Result<Vec<Hit>, QdrantError> {
        // Квантование с пересчётом: oversampling 2 даёт recall@10 0,94 (без него 0,82).
        // Коллекция без квантования параметр игнорирует.
        let mut pre = vec![json!({
            "query": dense, "using": DENSE, "limit": prefetch,
            "params": {"quantization": {"rescore": true, "oversampling": 2.0}}
        })];
        if !sparse.is_empty() {
            pre.push(json!({"query": sparse, "using": BM25, "limit": prefetch}));
        }
        let body = json!({
            "prefetch": pre,
            "query": {"fusion": "rrf"},
            "limit": top_k,
            "with_payload": true
        });
        let url = format!("{}/points/query", self.collection_url(name)?);
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        query_points(resp).await
    }

    /// Читает точки по id (без векторов). Отсутствующие id в ответе пропущены.
    pub async fn get_points(
        &self,
        name: &str,
        ids: &[PointId],
    ) -> Result<Vec<StoredPoint>, QdrantError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/points", self.collection_url(name)?);
        let body = json!({"ids": ids, "with_payload": true, "with_vector": false});
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        #[derive(Deserialize)]
        struct Envelope {
            result: Vec<StoredPoint>,
        }
        let env: Envelope = decode(check(resp).await?).await?;
        Ok(env.result)
    }

    /// Задаёт ключи payload у точек одним пакетным запросом. Заданные ключи заменяются целиком.
    pub async fn set_payloads(
        &self,
        name: &str,
        updates: Vec<(PointId, Value)>,
    ) -> Result<(), QdrantError> {
        if updates.is_empty() {
            return Ok(());
        }
        let url = format!("{}/points/batch?wait=true", self.collection_url(name)?);
        let operations: Vec<Value> = updates
            .into_iter()
            .map(|(id, payload)| json!({"set_payload": {"payload": payload, "points": [id]}}))
            .collect();
        let resp = self
            .send(
                self.http
                    .post(&url)
                    .json(&json!({ "operations": operations })),
            )
            .await?;
        check(resp).await?;
        Ok(())
    }

    /// Удаляет точки по id.
    pub async fn delete_points(&self, name: &str, ids: &[PointId]) -> Result<(), QdrantError> {
        if ids.is_empty() {
            return Ok(());
        }
        let url = format!("{}/points/delete?wait=true", self.collection_url(name)?);
        let resp = self
            .send(self.http.post(&url).json(&json!({ "points": ids })))
            .await?;
        check(resp).await?;
        Ok(())
    }

    /// Страница точек по фильтру. Возвращает точки и офсет следующей страницы.
    pub async fn scroll(
        &self,
        name: &str,
        filter: Value,
        limit: u64,
        offset: Option<PointId>,
        payload_keys: &[&str],
    ) -> Result<(Vec<StoredPoint>, Option<PointId>), QdrantError> {
        let url = format!("{}/points/scroll", self.collection_url(name)?);
        let mut body = json!({
            "filter": filter, "limit": limit,
            "with_payload": payload_keys, "with_vector": false
        });
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        #[derive(Deserialize)]
        struct Page {
            points: Vec<StoredPoint>,
            next_page_offset: Option<PointId>,
        }
        #[derive(Deserialize)]
        struct Envelope {
            result: Page,
        }
        let env: Envelope = decode(check(resp).await?).await?;
        Ok((env.result.points, env.result.next_page_offset))
    }

    /// Which of `ids` exist (no payload, no vectors).
    pub async fn existing_ids(
        &self,
        name: &str,
        ids: &[PointId],
    ) -> Result<Vec<PointId>, QdrantError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/points", self.collection_url(name)?);
        let body = json!({"ids": ids, "with_payload": false, "with_vector": false});
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        #[derive(Deserialize)]
        struct P {
            id: PointId,
        }
        #[derive(Deserialize)]
        struct Envelope {
            result: Vec<P>,
        }
        let env: Envelope = decode(check(resp).await?).await?;
        Ok(env.result.into_iter().map(|p| p.id).collect())
    }

    /// A page of point ids only (no payload, no vectors).
    pub async fn scroll_ids(
        &self,
        name: &str,
        limit: u64,
        offset: Option<PointId>,
    ) -> Result<(Vec<PointId>, Option<PointId>), QdrantError> {
        let url = format!("{}/points/scroll", self.collection_url(name)?);
        let mut body = json!({"limit": limit, "with_payload": false, "with_vector": false});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        #[derive(Deserialize)]
        struct P {
            id: PointId,
        }
        #[derive(Deserialize)]
        struct Page {
            points: Vec<P>,
            next_page_offset: Option<PointId>,
        }
        #[derive(Deserialize)]
        struct Envelope {
            result: Page,
        }
        let env: Envelope = decode(check(resp).await?).await?;
        Ok((
            env.result.points.into_iter().map(|p| p.id).collect(),
            env.result.next_page_offset,
        ))
    }

    /// Страница всех точек с payload и смысловым вектором (для переезда индекса).
    /// Гибридная схема — вектор `dense`, схема `Dense` — безымянный вектор.
    pub async fn scroll_vectors(
        &self,
        name: &str,
        limit: u64,
        offset: Option<PointId>,
    ) -> Result<(Vec<(PointId, Vec<f32>, Value)>, Option<PointId>), QdrantError> {
        let schema = self.collection_schema(name).await?;
        let url = format!("{}/points/scroll", self.collection_url(name)?);
        let with_vector = match schema {
            Schema::Hybrid => json!([DENSE]),
            Schema::Dense => json!(true),
        };
        let mut body = json!({"limit": limit, "with_payload": true, "with_vector": with_vector});
        if let Some(offset) = offset {
            body["offset"] = json!(offset);
        }
        let resp = self.send(self.http.post(&url).json(&body)).await?;
        #[derive(Deserialize)]
        struct P {
            id: PointId,
            #[serde(default)]
            payload: Value,
            #[serde(default)]
            vector: Value,
        }
        #[derive(Deserialize)]
        struct Page {
            points: Vec<P>,
            next_page_offset: Option<PointId>,
        }
        #[derive(Deserialize)]
        struct Envelope {
            result: Page,
        }
        let env: Envelope = decode(check(resp).await?).await?;
        let mut out = Vec::with_capacity(env.result.points.len());
        for p in env.result.points {
            let v = match schema {
                Schema::Hybrid => &p.vector[DENSE],
                Schema::Dense => &p.vector,
            };
            let v: Vec<f32> = serde_json::from_value(v.clone())
                .map_err(|e| QdrantError::Decode(format!("vector of point {:?}: {e}", p.id)))?;
            out.push((p.id, v, p.payload));
        }
        Ok((out, env.result.next_page_offset))
    }

    /// Имена коллекций.
    pub async fn list_collections(&self) -> Result<Vec<String>, QdrantError> {
        let url = format!("{}/collections", self.base);
        let resp = self.send(self.http.get(&url)).await?;
        let info: Value = decode(check(resp).await?).await?;
        let mut names: Vec<String> = info["result"]["collections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["name"].as_str().map(String::from))
            .collect();
        names.sort();
        Ok(names)
    }

    /// Схема, размер смыслового вектора и число точек коллекции.
    pub async fn collection_info(&self, name: &str) -> Result<(Schema, u64, u64), QdrantError> {
        let resp = self.send(self.http.get(self.collection_url(name)?)).await?;
        let info: Value = decode(check(resp).await?).await?;
        let (schema, dim) = schema_of(name, &info)?;
        let count = info["result"]["points_count"].as_u64().unwrap_or(0);
        Ok((schema, dim, count))
    }

    /// Число точек коллекции (`points_count`).
    pub async fn count_points(&self, name: &str) -> Result<u64, QdrantError> {
        Ok(self.collection_info(name).await?.2)
    }

    /// URL коллекции. Имя проверяется, чтобы оно не меняло путь или запрос.
    fn collection_url(&self, name: &str) -> Result<String, QdrantError> {
        if !is_valid_collection_name(name) {
            return Err(QdrantError::InvalidName(name.to_string()));
        }
        Ok(format!("{}/collections/{}", self.base, name))
    }

    /// Отправляет запрос с повтором. Последний ответ 5xx возвращается как есть: его разбирает `check`.
    async fn send(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response, QdrantError> {
        let max = self.retry.max_attempts.max(1);
        let mut delay = self.retry.base_delay;
        let mut attempt = 1;
        loop {
            let this = req.try_clone().expect("JSON request bodies can be cloned");
            let last = attempt >= max;
            match this.send().await {
                Ok(resp) => {
                    let s = resp.status();
                    let transient =
                        s.is_server_error() || s == reqwest::StatusCode::TOO_MANY_REQUESTS;
                    if !transient || last {
                        return Ok(resp);
                    }
                }
                Err(source) if last => {
                    return Err(QdrantError::Unavailable {
                        url: self.base.clone(),
                        source,
                    })
                }
                Err(_) => {}
            }
            tokio::time::sleep(delay).await;
            delay = delay.saturating_mul(2);
            attempt += 1;
        }
    }
}

/// Допустимое имя коллекции: 1–255 символов `A-Z a-z 0-9 _ -`.
/// Точки из ответа Query API.
async fn query_points(resp: reqwest::Response) -> Result<Vec<Hit>, QdrantError> {
    #[derive(Deserialize)]
    struct QueryResult {
        points: Vec<Hit>,
    }
    #[derive(Deserialize)]
    struct Envelope {
        result: QueryResult,
    }
    let env: Envelope = decode(check(resp).await?).await?;
    Ok(env.result.points)
}

/// Схема и размер смыслового вектора из ответа `GET /collections/{name}`.
fn schema_of(name: &str, info: &Value) -> Result<(Schema, u64), QdrantError> {
    let vectors = &info["result"]["config"]["params"]["vectors"];
    if let Some(size) = vectors["size"].as_u64() {
        return Ok((Schema::Dense, size));
    }
    vectors[DENSE]["size"]
        .as_u64()
        .map(|size| (Schema::Hybrid, size))
        .ok_or_else(|| QdrantError::Decode(format!("no vector size for collection {name}")))
}

pub fn is_valid_collection_name(name: &str) -> bool {
    (1..=255).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn check(resp: reqwest::Response) -> Result<reqwest::Response, QdrantError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().await.unwrap_or_default();
    Err(QdrantError::Status {
        status: status.as_u16(),
        body,
    })
}

async fn decode<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> Result<T, QdrantError> {
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| QdrantError::Decode(e.to_string()))?;
    serde_json::from_slice(&bytes).map_err(|e| QdrantError::Decode(e.to_string()))
}
