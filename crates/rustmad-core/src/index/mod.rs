//! Дисковый индекс: IVF (int8) + BM25, чтение `pread` без mmap векторов.
//! `DiskIndex` — асинхронная обёртка: каждая операция идёт в `spawn_blocking`.
//! Фоновых потоков и таймеров нет.

pub mod bm25;
pub mod collection;
pub mod ids;
pub mod kmeans;
pub mod lists;
pub mod migrate;
pub mod quant;
pub mod to_qdrant;

use crate::qdrant::{
    is_valid_collection_name, Hit, Point, PointId, QdrantError, Schema, StoredPoint,
};
use collection::{io, Collection};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct DiskIndex {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    /// `None` — [`auto_nprobe`] by the number of groups of the collection.
    nprobe: Option<usize>,
    cols: Mutex<HashMap<String, Arc<Collection>>>,
    /// Не больше `MAX_SEARCHES` поисков сразу: предел памяти на запросы.
    searches: Arc<tokio::sync::Semaphore>,
    active: AtomicUsize,
    peak: AtomicUsize,
}

/// Groups read per query when `[index] nprobe` is not set: max(16, groups / 32).
/// 4096 groups → 128 (recall@10 0.92 on 8.4 M points, 2026-12-03).
pub fn auto_nprobe(groups: usize) -> usize {
    (groups / 32).max(16)
}

/// Предел одновременных поисков.
pub const MAX_SEARCHES: usize = 4;

fn not_found() -> QdrantError {
    QdrantError::Status {
        status: 404,
        body: "collection not found".into(),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, QdrantError> + Send + 'static,
) -> Result<T, QdrantError> {
    tokio::task::spawn_blocking(f).await.map_err(io)?
}

impl DiskIndex {
    /// Открывает каталог индекса (создаёт, если его нет). Коллекции
    /// открываются при первом обращении.
    pub fn open(dir: PathBuf, nprobe: Option<usize>) -> Result<DiskIndex, QdrantError> {
        std::fs::create_dir_all(&dir).map_err(io)?;
        Ok(DiskIndex {
            inner: Arc::new(Inner {
                dir,
                nprobe: nprobe.map(|n| n.max(1)),
                cols: Mutex::new(HashMap::new()),
                searches: Arc::new(tokio::sync::Semaphore::new(MAX_SEARCHES)),
                active: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
            }),
        })
    }

    pub fn dir(&self) -> &std::path::Path {
        &self.inner.dir
    }

    /// Имена коллекций в каталоге.
    pub fn list_collections(&self) -> Result<Vec<String>, QdrantError> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(&self.inner.dir).map_err(io)? {
            let e = e.map_err(io)?;
            let name = e.file_name().to_string_lossy().into_owned();
            if is_valid_collection_name(&name) && e.path().join("meta.redb").exists() {
                out.push(name);
            }
        }
        out.sort();
        Ok(out)
    }

    /// Число точек коллекции.
    pub async fn count(&self, name: &str) -> Result<u64, QdrantError> {
        let c = self.col(name)?;
        blocking(move || c.len()).await
    }

    pub(crate) fn col(&self, name: &str) -> Result<Arc<Collection>, QdrantError> {
        if !is_valid_collection_name(name) {
            return Err(QdrantError::InvalidName(name.to_string()));
        }
        let mut cols = self.inner.cols.lock().unwrap();
        if let Some(c) = cols.get(name) {
            return Ok(c.clone());
        }
        let dir = self.inner.dir.join(name);
        if !dir.join("meta.redb").exists() {
            return Err(not_found());
        }
        let c = Arc::new(Collection::open(&dir)?);
        cols.insert(name.to_string(), c.clone());
        Ok(c)
    }

    pub async fn ensure_collection(&self, name: &str, dim: u64) -> Result<Schema, QdrantError> {
        let c = match self.col(name) {
            Ok(c) => c,
            Err(QdrantError::Status { status: 404, .. }) => {
                let this = self.clone();
                let name = name.to_string();
                blocking(move || {
                    let mut cols = this.inner.cols.lock().unwrap();
                    if let Some(c) = cols.get(&name) {
                        return Ok(c.clone());
                    }
                    let c = Arc::new(Collection::create(
                        &this.inner.dir.join(&name),
                        dim as usize,
                    )?);
                    cols.insert(name, c.clone());
                    Ok(c)
                })
                .await?
            }
            Err(e) => return Err(e),
        };
        if c.dim() as u64 != dim {
            return Err(QdrantError::DimMismatch {
                collection: name.to_string(),
                expected: dim,
                actual: c.dim() as u64,
            });
        }
        Ok(Schema::Hybrid)
    }

    pub async fn collection_schema(&self, name: &str) -> Result<Schema, QdrantError> {
        self.col(name).map(|_| Schema::Hybrid)
    }

    pub async fn delete_collection(&self, name: &str) -> Result<(), QdrantError> {
        self.col(name)?;
        let removed = self.inner.cols.lock().unwrap().remove(name);
        drop(removed);
        let dir = self.inner.dir.join(name);
        blocking(move || std::fs::remove_dir_all(dir).map_err(io)).await
    }

    /// Перестройка групп коллекции: обучение центров заново (`k_for(n)`).
    pub async fn rebuild(&self, name: &str) -> Result<(), QdrantError> {
        let c = self.col(name)?;
        blocking(move || c.rebuild(collection::SAMPLE_MAX, collection::TRAIN_ITERS)).await
    }

    pub async fn upsert(&self, name: &str, points: Vec<Point>) -> Result<(), QdrantError> {
        let c = self.col(name)?;
        blocking(move || c.upsert(points)).await
    }

    /// Наибольшее число одновременных поисков с открытия (для проверки предела).
    pub fn peak_searches(&self) -> usize {
        self.inner.peak.load(Ordering::SeqCst)
    }

    /// Поиск в пуле блокирующих потоков с учётом одновременных поисков.
    async fn searching<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, QdrantError> + Send + 'static,
    ) -> Result<T, QdrantError> {
        let inner = self.inner.clone();
        let permit = inner.searches.clone().acquire_owned().await.map_err(io)?;
        blocking(move || {
            let _permit = permit;
            let now = inner.active.fetch_add(1, Ordering::SeqCst) + 1;
            inner.peak.fetch_max(now, Ordering::SeqCst);
            let r = f();
            inner.active.fetch_sub(1, Ordering::SeqCst);
            r
        })
        .await
    }

    /// Смысловой поиск (общий для `search` и `search_using`).
    pub async fn search_dense(
        &self,
        name: &str,
        q: Vec<f32>,
        top_k: u64,
    ) -> Result<Vec<Hit>, QdrantError> {
        let c = self.col(name)?;
        let nprobe = self.inner.nprobe.unwrap_or_else(|| auto_nprobe(c.nlist()));
        self.searching(move || c.search_dense(&q, top_k as usize, nprobe))
            .await
    }

    /// Поиск по словам: id и счёт BM25.
    pub async fn search_bm25(
        &self,
        name: &str,
        query: &str,
        n: u64,
    ) -> Result<Vec<(PointId, f32)>, QdrantError> {
        let c = self.col(name)?;
        let query = query.to_string();
        self.searching(move || c.search_bm25(&query, n as usize))
            .await
    }

    /// Гибрид dense + BM25 (RRF). `query` — текст запроса для BM25.
    pub async fn search_hybrid(
        &self,
        name: &str,
        dense: Vec<f32>,
        query: &str,
        top_k: u64,
        prefetch: u64,
    ) -> Result<Vec<Hit>, QdrantError> {
        let c = self.col(name)?;
        let nprobe = self.inner.nprobe.unwrap_or_else(|| auto_nprobe(c.nlist()));
        let query = query.to_string();
        self.searching(move || {
            c.search_hybrid(&dense, &query, top_k as usize, prefetch as usize, nprobe)
        })
        .await
    }

    pub async fn get_points(
        &self,
        name: &str,
        ids: &[PointId],
    ) -> Result<Vec<StoredPoint>, QdrantError> {
        let c = self.col(name)?;
        let ids = ids.to_vec();
        blocking(move || c.get_points(&ids)).await
    }

    pub async fn get_vectors(
        &self,
        name: &str,
        ids: &[PointId],
        _using: Option<&str>,
    ) -> Result<Vec<(PointId, Vec<f32>, Value)>, QdrantError> {
        let c = self.col(name)?;
        let ids = ids.to_vec();
        blocking(move || c.get_vectors(&ids)).await
    }

    /// Ids in key order after `after`; see [`Collection::scroll_ids`].
    pub async fn scroll_ids(
        &self,
        name: &str,
        after: Option<PointId>,
        limit: usize,
    ) -> Result<(Vec<PointId>, Option<PointId>), QdrantError> {
        let c = self.col(name)?;
        blocking(move || c.scroll_ids(after.as_ref(), limit)).await
    }

    pub async fn contains(&self, name: &str, ids: &[PointId]) -> Result<Vec<bool>, QdrantError> {
        let c = self.col(name)?;
        let ids = ids.to_vec();
        blocking(move || c.contains(&ids)).await
    }

    pub async fn set_payloads(
        &self,
        name: &str,
        updates: Vec<(PointId, Value)>,
    ) -> Result<(), QdrantError> {
        let c = self.col(name)?;
        blocking(move || c.set_payloads(updates)).await
    }

    pub async fn delete_points(&self, name: &str, ids: &[PointId]) -> Result<(), QdrantError> {
        let c = self.col(name)?;
        let ids = ids.to_vec();
        blocking(move || c.delete_points(&ids).map(|_| ())).await
    }

    pub async fn scroll_series(
        &self,
        name: &str,
        series: &str,
        limit: u64,
        offset: Option<PointId>,
        payload_keys: &[&str],
    ) -> Result<(Vec<StoredPoint>, Option<PointId>), QdrantError> {
        let c = self.col(name)?;
        let series = series.to_string();
        let keys: Vec<String> = payload_keys.iter().map(|s| s.to_string()).collect();
        blocking(move || {
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            c.scroll_series(&series, limit, offset, &keys)
        })
        .await
    }
}
