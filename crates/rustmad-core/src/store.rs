//! Хранилище векторов: один тип для всех вызывающих, бэкенд выбирает настройка.

use crate::index::DiskIndex;
use crate::lexical::SparseVector;
use crate::qdrant::{Hit, Point, PointId, QdrantClient, QdrantError, Schema, StoredPoint};
use serde_json::{json, Value};
use std::path::PathBuf;

pub enum Store {
    /// Qdrant по HTTP. `migrating` — путь файла-флага переезда индекса.
    Qdrant {
        client: QdrantClient,
        migrating: Option<PathBuf>,
    },
    /// Файлы на диске (`crate::index`).
    Disk(DiskIndex),
}

/// Имя файла-флага переезда в каталоге индекса.
pub const MIGRATING_FILE: &str = "MIGRATING";

/// Хранилище по разделу `[index]`. `disk` открывает каталог и снимает флаг
/// переезда (переезд закончен); `qdrant` — клиент с флагом `<dir>/MIGRATING`.
pub fn store_from_config(cfg: &crate::config::Config) -> Result<Store, QdrantError> {
    let flag = cfg.index.dir.join(MIGRATING_FILE);
    match cfg.index.backend {
        crate::config::Backend::Disk => {
            let idx = DiskIndex::open(cfg.index.dir.clone(), cfg.index.nprobe)?;
            match std::fs::remove_file(&flag) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(QdrantError::Io(e.to_string()))
                }
                _ => {}
            }
            Ok(Store::Disk(idx))
        }
        crate::config::Backend::Qdrant => {
            Ok(Store::from(QdrantClient::new(&cfg.qdrant_url)).with_migrating_flag(flag))
        }
    }
}

impl From<QdrantClient> for Store {
    fn from(client: QdrantClient) -> Self {
        Store::Qdrant {
            client,
            migrating: None,
        }
    }
}

impl From<QdrantClient> for std::sync::Arc<Store> {
    fn from(client: QdrantClient) -> Self {
        std::sync::Arc::new(Store::from(client))
    }
}

impl Store {
    /// Идёт переезд индекса: у Qdrant задан флаг и файл флага есть.
    pub fn is_migrating(&self) -> bool {
        match self {
            Store::Qdrant {
                migrating: Some(p), ..
            } => p.exists(),
            _ => false,
        }
    }

    /// Запись в Qdrant во время переезда запрещена.
    fn guard(&self) -> Result<(), QdrantError> {
        if self.is_migrating() {
            Err(QdrantError::Migrating)
        } else {
            Ok(())
        }
    }

    /// Флаг переезда: пока файл есть, записи в Qdrant запрещены.
    pub fn with_migrating_flag(self, path: PathBuf) -> Self {
        match self {
            Store::Qdrant { client, .. } => Store::Qdrant {
                client,
                migrating: Some(path),
            },
            disk => disk,
        }
    }

    pub async fn ensure_collection(&self, name: &str, dim: u64) -> Result<Schema, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                if self.is_migrating() {
                    // Существующую коллекцию принимаем, новую не создаём.
                    client.collection_schema(name).await.map_err(|e| match e {
                        QdrantError::Status { status: 404, .. } => QdrantError::Migrating,
                        e => e,
                    })?;
                }
                client.ensure_collection(name, dim).await
            }
            Store::Disk(d) => d.ensure_collection(name, dim).await,
        }
    }

    pub async fn collection_schema(&self, name: &str) -> Result<Schema, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => client.collection_schema(name).await,
            Store::Disk(d) => d.collection_schema(name).await,
        }
    }

    pub async fn delete_collection(&self, name: &str) -> Result<(), QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                self.guard()?;
                client.delete_collection(name).await
            }
            Store::Disk(d) => d.delete_collection(name).await,
        }
    }

    pub async fn upsert(&self, name: &str, points: Vec<Point>) -> Result<(), QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                self.guard()?;
                client.upsert(name, points).await
            }
            Store::Disk(d) => d.upsert(name, points).await,
        }
    }

    /// Ближайшие `top_k` точек по смысловому вектору (схема `Dense`).
    pub async fn search(
        &self,
        name: &str,
        vector: Vec<f32>,
        top_k: u64,
    ) -> Result<Vec<Hit>, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => client.search(name, vector, top_k, None).await,
            Store::Disk(d) => d.search_dense(name, vector, top_k).await,
        }
    }

    pub async fn search_using(
        &self,
        name: &str,
        vector: Vec<f32>,
        using: Option<&str>,
        top_k: u64,
        rescore: bool,
    ) -> Result<Vec<Hit>, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                client
                    .search_using(name, vector, using, top_k, rescore)
                    .await
            }
            Store::Disk(d) => d.search_dense(name, vector, top_k).await,
        }
    }

    pub async fn get_vectors(
        &self,
        name: &str,
        ids: &[PointId],
        using: Option<&str>,
    ) -> Result<Vec<(PointId, Vec<f32>, Value)>, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => client.get_vectors(name, ids, using).await,
            Store::Disk(d) => d.get_vectors(name, ids, using).await,
        }
    }

    /// Гибрид dense + BM25 (RRF). Qdrant берёт `sparse`, диск — текст `query`.
    pub async fn search_hybrid(
        &self,
        name: &str,
        dense: Vec<f32>,
        sparse: SparseVector,
        query: &str,
        top_k: u64,
        prefetch: u64,
    ) -> Result<Vec<Hit>, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                client
                    .search_hybrid(name, dense, sparse, top_k, prefetch)
                    .await
            }
            Store::Disk(d) => d.search_hybrid(name, dense, query, top_k, prefetch).await,
        }
    }

    pub async fn get_points(
        &self,
        name: &str,
        ids: &[PointId],
    ) -> Result<Vec<StoredPoint>, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => client.get_points(name, ids).await,
            Store::Disk(d) => d.get_points(name, ids).await,
        }
    }

    pub async fn set_payloads(
        &self,
        name: &str,
        updates: Vec<(PointId, Value)>,
    ) -> Result<(), QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                self.guard()?;
                client.set_payloads(name, updates).await
            }
            Store::Disk(d) => d.set_payloads(name, updates).await,
        }
    }

    pub async fn delete_points(&self, name: &str, ids: &[PointId]) -> Result<(), QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                self.guard()?;
                client.delete_points(name, ids).await
            }
            Store::Disk(d) => d.delete_points(name, ids).await,
        }
    }

    /// Страница точек, у которых есть источник серии `series`.
    pub async fn scroll_series(
        &self,
        name: &str,
        series: &str,
        limit: u64,
        offset: Option<PointId>,
        payload_keys: &[&str],
    ) -> Result<(Vec<StoredPoint>, Option<PointId>), QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                let filter =
                    json!({"must": [{"key": "sources[].series", "match": {"value": series}}]});
                client
                    .scroll(name, filter, limit, offset, payload_keys)
                    .await
            }
            Store::Disk(d) => {
                d.scroll_series(name, series, limit, offset, payload_keys)
                    .await
            }
        }
    }

    pub async fn list_collections(&self) -> Result<Vec<String>, QdrantError> {
        match self {
            Store::Qdrant { client, .. } => client.list_collections().await,
            Store::Disk(d) => d.list_collections(),
        }
    }

    /// A page of all points with their payload (`keys`; empty — whole payload).
    pub async fn scroll_payload(
        &self,
        name: &str,
        limit: u64,
        offset: Option<PointId>,
        keys: &[&str],
    ) -> Result<(Vec<StoredPoint>, Option<PointId>), QdrantError> {
        match self {
            Store::Qdrant { client, .. } => {
                client.scroll(name, json!({}), limit, offset, keys).await
            }
            Store::Disk(d) => {
                let (ids, next) = d.scroll_ids(name, offset, limit as usize).await?;
                Ok((d.get_points(name, &ids).await?, next))
            }
        }
    }
}
