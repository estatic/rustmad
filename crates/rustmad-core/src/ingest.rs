//! Конвейер индексации: источник статей → текст → фрагменты → эмбеддинги → Qdrant.
//!
//! Работает пачками статей. После каждой пачки вызывается `on_progress`;
//! при сбое ошибка содержит офсет, с которого продолжить.
//!
//! Слияние, уровень 1 (DESIGN «Слияние знаний»): id точки = UUIDv5 от SHA-256
//! нормализованного текста фрагмента. Одинаковый текст из разных источников —
//! одна точка со списком `sources`; эмбеддинг считается один раз. После полного
//! прохода источники этой серии со старой версией удаляются; точка без источников
//! удаляется.

// `IngestError` несёт прогресс для возобновления; создаётся раз за задачу — размер не важен.
#![allow(clippy::result_large_err)]

use crate::chunk::{chunk, ChunkError};
use crate::embed::{EmbedError, Embedder};
use crate::qdrant::{Point, PointId, QdrantError, Schema};
use crate::store::Store;
use crate::zim_reader::DEFAULT_MAX_ARTICLE_BYTES;
use crate::zim_reader::{Article, ZimError, ZimReader};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngestOptions {
    /// Максимальная длина фрагмента, символов.
    pub max_chars: usize,
    /// Перекрытие фрагментов, символов.
    pub overlap: usize,
    /// Статей в пачке (единица прогресса и возобновления).
    pub batch_articles: usize,
    /// Текстов в одном запросе к провайдеру эмбеддингов.
    pub embed_batch: usize,
    /// Размерность векторов коллекции.
    pub dim: u64,
    /// Статьи больше этого размера (байт HTML) пропускаются.
    pub max_article_bytes: usize,
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            max_chars: 1200,
            overlap: 200,
            batch_articles: 32,
            embed_batch: 32,
            dim: 768,
            max_article_bytes: DEFAULT_MAX_ARTICLE_BYTES,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct IngestProgress {
    pub articles_total: usize,
    /// Офсет: статьи `[0, articles_done)` проиндексированы.
    pub articles_done: usize,
    /// Новых фрагментов: эмбеддинг посчитан, точка создана.
    pub chunks_embedded: u64,
    /// Существующих точек, у которых изменился список источников.
    pub chunks_updated: u64,
    /// Фрагментов без изменений: точка с этим источником уже есть.
    pub chunks_skipped: u64,
    /// Точек удалено: у них не осталось источников.
    pub chunks_removed: u64,
    /// Статей пропущено: ошибка чтения (например, повреждённый кластер ZIM).
    pub articles_failed: u64,
    /// Итог очистки устаревших источников серии.
    pub cleanup: CleanupStatus,
    /// Версия источника (UUID архива), если цепочка проходов начата с 0 этой версией:
    /// тогда офсет можно продолжить с очисткой в конце. `None` — продолжение без
    /// доказательства (офсет прежних версий rustmad): очистка не выполняется.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zim_uuid: Option<String>,
}

/// Продолжение индексации: офсет, версия источника (UUID архива) и ошибки чтения
/// прежних частей цепочки проходов. `Resume::default()` — проход с 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resume {
    pub offset: usize,
    pub zim_uuid: Option<String>,
    pub articles_failed: u64,
}

/// Итог очистки. Пропуск виден в статусе задачи, а не молчит.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupStatus {
    /// Проход ещё идёт или прерван.
    #[default]
    Pending,
    Done,
    /// Проход начат не с нуля: повторите импорт с офсета 0.
    SkippedPartialPass,
    /// Часть статей не прочитана: удалять их старые источники нельзя.
    SkippedReadErrors,
    /// У архива нет даты: нельзя доказать, что версия новее.
    SkippedUndated,
}

#[derive(Debug, thiserror::Error)]
pub enum IngestCause {
    #[error(transparent)]
    Zim(#[from] ZimError),
    #[error(transparent)]
    Chunk(#[from] ChunkError),
    #[error(transparent)]
    Embed(#[from] EmbedError),
    #[error(transparent)]
    Qdrant(#[from] QdrantError),
    #[error(transparent)]
    Wiki(#[from] crate::wiki::WikiError),
    /// Сбой фоновой задачи вне индексации (перевод E.1: источник, модель).
    #[error("{0}")]
    Task(String),
}

#[derive(Debug, thiserror::Error)]
#[error("ingest stopped; resume from article offset {resume_offset}: {cause}")]
pub struct IngestError {
    pub resume_offset: usize,
    pub progress: IngestProgress,
    #[source]
    pub cause: IngestCause,
}

/// Источник статей с серией и версией. Для ZIM: серия — метаданные `Name`,
/// версия — UUID архива, дата — метаданные `Date` (`YYYY-MM-DD`).
pub trait ArticleSource {
    fn series(&self) -> &str;
    fn version(&self) -> &str;
    /// Дата версии. Очистка старых версий идёт только для источника с датой.
    fn date(&self) -> Option<&str>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn article(&self, index: usize) -> Result<Article, ZimError>;
    /// Язык текста, если он помечен (перевод E.1). Попадает в payload источника.
    fn lang(&self) -> Option<&str> {
        None
    }
}

/// Архив ZIM как источник статей.
pub struct ZimSource {
    reader: ZimReader,
    ids: Vec<u32>,
    series: String,
    version: String,
    date: Option<String>,
}

impl ZimSource {
    /// Без поля `Name` серия — `uuid:<UUID>`: архив не связан с другими версиями.
    pub fn open(path: &Path, max_article_bytes: usize) -> Result<Self, ZimError> {
        let reader = ZimReader::open(path)?.with_max_article_bytes(max_article_bytes);
        let ids = reader.article_ids()?;
        let version = reader.uuid();
        let series = reader
            .metadata("Name")
            .unwrap_or_else(|| format!("uuid:{version}"));
        let date = reader.metadata("Date");
        Ok(Self {
            reader,
            ids,
            series,
            version,
            date,
        })
    }
}

impl ArticleSource for ZimSource {
    fn series(&self) -> &str {
        &self.series
    }
    fn version(&self) -> &str {
        &self.version
    }
    fn date(&self) -> Option<&str> {
        self.date.as_deref()
    }
    fn len(&self) -> usize {
        self.ids.len()
    }
    fn article(&self, index: usize) -> Result<Article, ZimError> {
        self.reader.article(self.ids[index])
    }
}

/// Выполняет `f` в пуле блокирующих потоков. Паника `f` продолжается в вызывающей задаче.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

/// Статьи в памяти как источник (страницы вики и другие небольшие источники).
pub struct ArticleList {
    series: String,
    version: String,
    articles: Vec<Article>,
    lang: Option<String>,
}

impl ArticleList {
    /// Новый снимок серии (версия — момент создания).
    pub fn new(series: &str, articles: Vec<Article>) -> Self {
        Self {
            series: series.to_string(),
            version: snapshot_version(),
            articles,
            lang: None,
        }
    }

    /// Помечает язык текста.
    pub fn with_lang(mut self, lang: &str) -> Self {
        self.lang = Some(lang.to_string());
        self
    }
}

impl ArticleSource for ArticleList {
    fn series(&self) -> &str {
        &self.series
    }
    fn version(&self) -> &str {
        &self.version
    }
    /// Версия — момент снимка: она же дата, строки сравнимы.
    fn date(&self) -> Option<&str> {
        Some(&self.version)
    }
    fn len(&self) -> usize {
        self.articles.len()
    }
    fn article(&self, index: usize) -> Result<Article, ZimError> {
        Ok(self.articles[index].clone())
    }
    fn lang(&self) -> Option<&str> {
        self.lang.as_deref()
    }
}

/// Версия снимка: наносекунды от эпохи, 20 цифр (строковый порядок = порядок времени).
fn snapshot_version() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:020}")
}

/// SHA-256 (hex) текста с нормализованными пробелами.
pub fn content_hash(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let digest = Sha256::digest(normalized.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// id точки фрагмента: UUIDv5 от хэша содержимого.
pub fn chunk_point_id(content_hash: &str) -> PointId {
    let key = format!("rustmad:chunk:{content_hash}");
    PointId::Uuid(Uuid::new_v5(&Uuid::NAMESPACE_URL, key.as_bytes()).to_string())
}

/// Наибольшее число записей в `sources` одной точки. Шаблонный текст встречается
/// в тысячах статей; без предела payload растёт до лимита запроса Qdrant.
pub const MAX_SOURCES: usize = 64;

/// Записей в одном запросе scroll / set_payload при очистке.
const PAGE: u64 = 256;

/// Замок источников точек. Пачка индексации и страница очистки читают `sources`,
/// меняют список и пишут его целиком. Без замка удаление одного файла и индексация
/// другого затирают изменения друг друга на общих точках.
pub fn sources_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &LOCK
}

pub struct Ingestor<'a> {
    qdrant: &'a Store,
    embedder: &'a Embedder,
    opts: IngestOptions,
}

/// Состояние точки внутри пачки.
struct Work {
    text: String,
    hash: String,
    sources: Vec<Value>,
    /// Часть источников не записана: достигнут `MAX_SOURCES`.
    truncated: bool,
    is_new: bool,
    dirty: bool,
}

impl<'a> Ingestor<'a> {
    pub fn new(qdrant: &'a Store, embedder: &'a Embedder, opts: IngestOptions) -> Self {
        Self {
            qdrant,
            embedder,
            opts,
        }
    }

    /// Индексирует статьи ZIM, начиная с `start_offset`, в коллекцию `collection`.
    /// Офсет без версии архива: очистки в конце нет (см. `ingest_zim_resume`).
    pub async fn ingest_zim(
        &self,
        path: &Path,
        collection: &str,
        start_offset: usize,
        on_progress: impl FnMut(&IngestProgress),
    ) -> Result<IngestProgress, IngestError> {
        let resume = Resume {
            offset: start_offset,
            ..Resume::default()
        };
        self.ingest_zim_resume(path, collection, &resume, on_progress)
            .await
    }

    /// Индексирует статьи ZIM с продолжением цепочки проходов (см. `ingest_source_resume`).
    pub async fn ingest_zim_resume(
        &self,
        path: &Path,
        collection: &str,
        resume: &Resume,
        on_progress: impl FnMut(&IngestProgress),
    ) -> Result<IngestProgress, IngestError> {
        let start_offset = resume.offset;
        let progress = IngestProgress {
            articles_done: start_offset,
            ..IngestProgress::default()
        };
        chunk("", self.opts.max_chars, self.opts.overlap).map_err(|e| IngestError {
            resume_offset: start_offset,
            progress: progress.clone(),
            cause: e.into(),
        })?;
        // Открытие читает весь каталог архива: вне потоков рантайма.
        let (path, max) = (path.to_path_buf(), self.opts.max_article_bytes);
        let source = blocking(move || ZimSource::open(&path, max))
            .await
            .map_err(|e| IngestError {
                resume_offset: start_offset,
                progress,
                cause: e.into(),
            })?;
        self.ingest_source_resume(Arc::new(source), collection, resume, on_progress)
            .await
    }

    /// Индексирует все страницы вики в коллекцию (серия `wiki`). Каждый вызов — новый
    /// снимок: правленые и удалённые страницы теряют старые фрагменты при очистке.
    pub async fn ingest_wiki(
        &self,
        reader: &crate::wiki::WikiReader,
        collection: &str,
        on_progress: impl FnMut(&IngestProgress),
    ) -> Result<IngestProgress, IngestError> {
        let pages = reader.pages().await.map_err(|e| IngestError {
            resume_offset: 0,
            progress: IngestProgress::default(),
            cause: e.into(),
        })?;
        let articles = pages
            .into_iter()
            .enumerate()
            .map(|(i, p)| Article {
                id: i as u32,
                url: format!("/wiki/{}", p.slug),
                title: p.title,
                text: p.body,
            })
            .collect();
        let source = ArticleList::new("wiki", articles);
        self.ingest_source(Arc::new(source), collection, 0, on_progress)
            .await
    }

    /// Индексирует источник с офсета `start_offset`. После прохода с нуля
    /// удаляет устаревшие источники этой серии.
    pub async fn ingest_source<S: ArticleSource + Send + Sync + 'static>(
        &self,
        source: Arc<S>,
        collection: &str,
        start_offset: usize,
        on_progress: impl FnMut(&IngestProgress),
    ) -> Result<IngestProgress, IngestError> {
        let resume = Resume {
            offset: start_offset,
            ..Resume::default()
        };
        self.ingest_source_resume(source, collection, &resume, on_progress)
            .await
    }

    /// Индексирует источник, продолжая цепочку проходов `resume`.
    /// - офсет 0 — новая цепочка;
    /// - версия `resume.zim_uuid` совпала — продолжение: статьи `[0, офсет)` прочитаны
    ///   прежними частями цепочки, в конце очистка (если ошибок чтения не было за всю цепочку);
    /// - версия другая (файл подменили) — проход с 0;
    /// - версии нет (офсет прежних версий rustmad) — продолжение без очистки.
    pub async fn ingest_source_resume<S: ArticleSource + Send + Sync + 'static>(
        &self,
        source: Arc<S>,
        collection: &str,
        resume: &Resume,
        mut on_progress: impl FnMut(&IngestProgress),
    ) -> Result<IngestProgress, IngestError> {
        let version = source.version().to_string();
        let (start_offset, chain_failed) = match &resume.zim_uuid {
            _ if resume.offset == 0 => (0, Some(0)),
            Some(v) if *v == version => (resume.offset, Some(resume.articles_failed)),
            Some(v) => {
                eprintln!(
                    "rustmad-core: offset {} belongs to archive {v}, not {version}; restart from 0",
                    resume.offset
                );
                (0, Some(0))
            }
            None => (resume.offset, None),
        };
        let mut progress = IngestProgress {
            articles_done: start_offset,
            articles_failed: chain_failed.unwrap_or(0),
            zim_uuid: chain_failed.map(|_| version),
            ..IngestProgress::default()
        };
        let fail = |progress: &IngestProgress, cause: IngestCause| IngestError {
            resume_offset: progress.articles_done,
            progress: progress.clone(),
            cause,
        };

        chunk("", self.opts.max_chars, self.opts.overlap).map_err(|e| fail(&progress, e.into()))?;
        let total = source.len();
        progress.articles_total = total;
        progress.articles_done = start_offset.min(total);
        let schema = self
            .qdrant
            .ensure_collection(collection, self.opts.dim)
            .await
            .map_err(|e| fail(&progress, e.into()))?;

        let batch = self.opts.batch_articles.max(1);
        while progress.articles_done < total {
            let end = (progress.articles_done + batch).min(total);
            self.ingest_batch(
                &source,
                progress.articles_done..end,
                collection,
                schema,
                &mut progress,
            )
            .await
            .map_err(|e| fail(&progress, e))?;
            progress.articles_done = end;
            on_progress(&progress);
        }

        // Очистка только после цепочки проходов с нуля одной версией: при старте с офсета
        // без доказательства статьи [0, офсет) могли быть не прочитаны, и их источники
        // старой версии удалять нельзя. Тогда — импорт с нуля (эмбеддинги не пересчитываются).
        progress.cleanup = if progress.zim_uuid.is_none() {
            CleanupStatus::SkippedPartialPass
        } else if progress.articles_failed > 0 {
            CleanupStatus::SkippedReadErrors
        } else if source.date().is_none() {
            CleanupStatus::SkippedUndated
        } else {
            self.drop_stale(source.as_ref(), collection, &mut progress)
                .await
                .map_err(|e| fail(&progress, e))?;
            CleanupStatus::Done
        };
        Ok(progress)
    }

    async fn ingest_batch<S: ArticleSource + Send + Sync + 'static>(
        &self,
        source: &Arc<S>,
        range: std::ops::Range<usize>,
        collection: &str,
        schema: Schema,
        progress: &mut IngestProgress,
    ) -> Result<(), IngestCause> {
        // 1. Фрагменты пачки: (id, хэш, текст, запись источника).
        // Чтение, разбор HTML и хэши — работа CPU и диска: вне потоков рантайма.
        let (src, opts) = (source.clone(), self.opts);
        let (occurrences, failed) = blocking(move || {
            let mut occurrences = Vec::new();
            let mut failed = 0u64;
            for i in range {
                // Одна нечитаемая статья не останавливает весь архив.
                let article = match src.article(i) {
                    Ok(a) => a,
                    Err(e @ ZimError::Read { .. }) => {
                        eprintln!("rustmad-core: skip article {i}: {e}");
                        failed += 1;
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                for c in chunk(&article.text, opts.max_chars, opts.overlap)? {
                    let hash = content_hash(&c.text);
                    let mut entry = json!({
                        "series": src.series(),
                        "zim_uuid": src.version(),
                        "date": src.date(),
                        "url": article.url,
                        "title": article.title,
                    });
                    if let Some(lang) = src.lang() {
                        entry["lang"] = json!(lang);
                    }
                    occurrences.push((chunk_point_id(&hash), hash, c.text, entry));
                }
            }
            Ok::<_, IngestCause>((occurrences, failed))
        })
        .await?;
        progress.articles_failed += failed;

        // 2. Уже существующие точки. От чтения до записи — под замком источников.
        let _sources = sources_lock().lock().await;
        let mut seen = HashSet::new();
        let ids: Vec<PointId> = occurrences
            .iter()
            .filter(|(id, ..)| seen.insert(id.clone()))
            .map(|(id, ..)| id.clone())
            .collect();
        let mut existing: HashMap<PointId, Value> = self
            .qdrant
            .get_points(collection, &ids)
            .await?
            .into_iter()
            .map(|p| (p.id, p.payload))
            .collect();

        // 3. Слияние источников.
        let mut work: HashMap<PointId, Work> = HashMap::new();
        for (id, hash, text, entry) in occurrences {
            let w = work
                .entry(id.clone())
                .or_insert_with(|| match existing.remove(&id) {
                    Some(payload) => Work {
                        text: String::new(),
                        hash: String::new(),
                        sources: payload["sources"].as_array().cloned().unwrap_or_default(),
                        truncated: payload["sources_truncated"].as_bool().unwrap_or(false),
                        is_new: false,
                        dirty: false,
                    },
                    None => Work {
                        text,
                        hash,
                        sources: Vec::new(),
                        truncated: false,
                        is_new: true,
                        dirty: false,
                    },
                });
            let same = w
                .sources
                .iter()
                .position(|s| s["series"] == entry["series"] && s["url"] == entry["url"]);
            match same {
                Some(pos) => {
                    if w.sources[pos] != entry {
                        w.sources[pos] = entry;
                        w.dirty = true;
                    }
                    progress.chunks_skipped += 1;
                }
                None if w.sources.len() < MAX_SOURCES => {
                    if w.is_new && w.sources.is_empty() {
                        progress.chunks_embedded += 1;
                    } else {
                        progress.chunks_updated += 1;
                    }
                    w.sources.push(entry);
                    w.dirty = true;
                }
                None => {
                    // Список полон. Серии нужна одна запись текущей версии, иначе очистка
                    // удалит точку, хотя текст есть в новой версии. Вытесняем запись
                    // этой же серии другой версии; записи других серий не трогаем.
                    if !w.truncated {
                        w.truncated = true;
                        w.dirty = true;
                    }
                    let same_series = |s: &Value| s["series"] == entry["series"];
                    let has_current = w
                        .sources
                        .iter()
                        .any(|s| same_series(s) && s["zim_uuid"] == entry["zim_uuid"]);
                    match w.sources.iter().position(same_series) {
                        Some(pos) if !has_current => {
                            w.sources[pos] = entry;
                            w.dirty = true;
                            progress.chunks_updated += 1;
                        }
                        _ => progress.chunks_skipped += 1,
                    }
                }
            }
        }

        // 4. Новые точки: эмбеддинг и запись. Существующие: только `sources`.
        let mut new_points = Vec::new();
        let mut updates = Vec::new();
        for id in ids {
            let w = work.remove(&id).expect("every id has work");
            if w.is_new {
                new_points.push((id, w));
            } else if w.dirty {
                updates.push((
                    id,
                    json!({ "sources": w.sources, "sources_truncated": w.truncated }),
                ));
            }
        }
        for group in new_points.chunks(self.opts.embed_batch.max(1)) {
            let texts: Vec<String> = group.iter().map(|(_, w)| w.text.clone()).collect();
            let vectors = self.embedder.embed_documents(&texts).await?;
            let points = group
                .iter()
                .zip(vectors)
                .map(|((id, w), vector)| Point {
                    id: id.clone(),
                    vector,
                    // B.6: BM25 по тексту и заголовкам статей — только в гибридной коллекции.
                    sparse: (schema == Schema::Hybrid).then(|| {
                        let titles: Vec<&str> = w
                            .sources
                            .iter()
                            .filter_map(|s| s["title"].as_str())
                            .collect();
                        crate::lexical::doc_vector(&w.text, &titles)
                    }),
                    payload: json!({
                        "type": "zim",
                        "content_hash": w.hash,
                        "text": w.text,
                        "sources": w.sources,
                        "sources_truncated": w.truncated,
                    }),
                })
                .collect();
            self.qdrant.upsert(collection, points).await?;
        }
        for group in updates.chunks(PAGE as usize) {
            self.qdrant.set_payloads(collection, group.to_vec()).await?;
        }
        Ok(())
    }

    /// Убирает источники серии с другой версией и датой раньше даты источника;
    /// точку без источников удаляет. Без даты у источника или записи — ничего не удаляет:
    /// более старый или подменённый архив не стирает новую версию.
    async fn drop_stale(
        &self,
        source: &(impl ArticleSource + ?Sized),
        collection: &str,
        progress: &mut IngestProgress,
    ) -> Result<(), IngestCause> {
        let (series, version) = (source.series(), source.version());
        let Some(date) = source.date() else {
            return Ok(());
        };
        let is_stale = |s: &Value| {
            s["series"] == series
                && s["zim_uuid"] != version
                && s["date"].as_str().is_some_and(|d| d < date)
        };
        self.prune(collection, series, is_stale, progress).await
    }

    /// Убирает из индекса источники файла: серия `series`, версия `version`
    /// (`None` — все версии серии). Точку без источников удаляет.
    /// Коллекции нет — удалять нечего.
    pub async fn remove_sources(
        &self,
        collection: &str,
        series: &str,
        version: Option<&str>,
    ) -> Result<IngestProgress, IngestCause> {
        let mut progress = IngestProgress::default();
        let matches =
            |s: &Value| s["series"] == series && version.is_none_or(|v| s["zim_uuid"] == v);
        match self.prune(collection, series, matches, &mut progress).await {
            Err(IngestCause::Qdrant(crate::qdrant::QdrantError::Status {
                status: 404, ..
            })) => Ok(progress),
            r => r.map(|_| progress),
        }
    }

    /// Проход по точкам серии: источники, для которых `drop` истинно, убираются.
    async fn prune(
        &self,
        collection: &str,
        series: &str,
        drop: impl Fn(&Value) -> bool,
        progress: &mut IngestProgress,
    ) -> Result<(), IngestCause> {
        let is_stale = drop;
        let mut offset = None;
        loop {
            let _sources = sources_lock().lock().await;
            let (page, next) = self
                .qdrant
                .scroll_series(collection, series, PAGE, offset, &["sources"])
                .await?;
            let mut deletes = Vec::new();
            let mut updates = Vec::new();
            for p in page {
                let sources = p.payload["sources"].as_array().cloned().unwrap_or_default();
                let keep: Vec<Value> = sources.iter().filter(|s| !is_stale(s)).cloned().collect();
                if keep.len() == sources.len() {
                    continue;
                }
                if keep.is_empty() {
                    deletes.push(p.id);
                } else {
                    updates.push((p.id, json!({ "sources": keep })));
                }
            }
            progress.chunks_removed += deletes.len() as u64;
            progress.chunks_updated += updates.len() as u64;
            self.qdrant.delete_points(collection, &deletes).await?;
            self.qdrant.set_payloads(collection, updates).await?;
            match next {
                Some(n) => offset = Some(n),
                None => return Ok(()),
            }
        }
    }
}
