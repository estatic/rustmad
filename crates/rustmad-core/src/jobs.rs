//! Фоновые задачи индексации: запуск, статус, ограничение путей каталогом библиотеки.

use crate::embed::Embedder;
use crate::ingest::{IngestCause, IngestError, IngestOptions, IngestProgress, Ingestor};
use crate::qdrant::is_valid_collection_name;
use crate::store::Store;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobStatus {
    pub id: String,
    pub path: String,
    pub collection: String,
    pub state: JobState,
    pub progress: IngestProgress,
    /// С какого офсета продолжить после сбоя.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Пере-индексация всей библиотеки (C.1): сколько файлов всего и готово.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_total: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_done: Option<usize>,
    /// Секунд с начала задачи (индикатор прогресса).
    pub elapsed_secs: u64,
    /// Оценка оставшегося времени по темпу с начала задачи.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta_secs: Option<u64>,
    /// Unix time (s) when the job ended; none while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    #[serde(skip)]
    started: Option<std::time::Instant>,
    #[serde(skip)]
    start_offset: usize,
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl JobStatus {
    /// A job for tests of the task list (`files` = (done, total) of a re-index).
    #[doc(hidden)]
    pub fn for_test(
        path: &str,
        state: JobState,
        progress: IngestProgress,
        files: Option<(usize, usize)>,
    ) -> JobStatus {
        JobStatus {
            id: format!("job-{path}"),
            path: path.into(),
            collection: "library".into(),
            state,
            progress,
            resume_offset: None,
            error: None,
            files_total: files.map(|f| f.1),
            files_done: files.map(|f| f.0),
            elapsed_secs: 0,
            eta_secs: None,
            finished_at: None,
            started: None,
            start_offset: 0,
        }
    }
}

/// Осталось секунд: статьи после `start` за `elapsed` с — темп; нет данных или всё готово — `None`.
pub fn eta_secs(start: usize, done: usize, total: usize, elapsed: u64) -> Option<u64> {
    let fresh = done.saturating_sub(start) as u64;
    if fresh == 0 || elapsed == 0 || done >= total {
        return None;
    }
    Some((total - done) as u64 * elapsed / fresh)
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StartError {
    #[error("{0}")]
    Invalid(String),
    #[error("another ingest job is running")]
    Busy,
}

type Jobs = Arc<Mutex<HashMap<String, JobStatus>>>;

/// Как часто задача ZIM пишет офсет продолжения в манифест.
const RESUME_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

pub struct IngestService {
    qdrant: Arc<Store>,
    embedder: Arc<Embedder>,
    library_dir: PathBuf,
    opts: IngestOptions,
    jobs: Jobs,
    /// Расшифровка аудио и видео (H.1). Нет — такие файлы не индексируются.
    transcribe: Option<crate::config::TranscribeCfg>,
    /// Кэш переводов (E.1): удаление ZIM убирает переводы статей этой книги (M6).
    translator: Option<Arc<crate::translate::Translator>>,
}

impl IngestService {
    pub fn with_translator(mut self, t: Arc<crate::translate::Translator>) -> Self {
        self.translator = Some(t);
        self
    }

    pub fn with_transcribe(mut self, cfg: crate::config::TranscribeCfg) -> Self {
        self.transcribe = Some(cfg);
        self
    }

    pub fn new(
        qdrant: Arc<Store>,
        embedder: Arc<Embedder>,
        library_dir: PathBuf,
        opts: IngestOptions,
    ) -> Self {
        Self {
            qdrant,
            embedder,
            library_dir,
            opts,
            jobs: Arc::new(Mutex::new(HashMap::new())),
            transcribe: None,
            translator: None,
        }
    }

    pub fn status(&self, id: &str) -> Option<JobStatus> {
        let mut s = self.jobs.lock().unwrap().get(id).cloned()?;
        if let Some(t) = s.started {
            if s.state == JobState::Running {
                s.elapsed_secs = t.elapsed().as_secs();
                s.eta_secs = eta_secs(
                    s.start_offset,
                    s.progress.articles_done,
                    s.progress.articles_total,
                    s.elapsed_secs,
                );
            }
        }
        Some(s)
    }

    pub fn library_dir(&self) -> &Path {
        &self.library_dir
    }

    /// All known jobs with live elapsed time and ETA.
    pub fn list(&self) -> Vec<JobStatus> {
        let ids: Vec<String> = self.jobs.lock().unwrap().keys().cloned().collect();
        ids.iter().filter_map(|id| self.status(id)).collect()
    }

    /// Проверяет запрос и запускает задачу в фоне. Возвращает id задачи.
    pub fn start(&self, path: &str, collection: &str, offset: usize) -> Result<String, StartError> {
        check_collection(collection)?;
        let file = resolve_in_library(&self.library_dir, path)?;
        let id = self.register(path, collection, offset, None)?;

        let (qdrant, embedder, opts) = (self.qdrant.clone(), self.embedder.clone(), self.opts);
        let (jobs, job_id, collection) = (self.jobs.clone(), id.clone(), collection.to_string());
        let progress_jobs = jobs.clone();
        let progress_id = job_id.clone();
        spawn_job(jobs, job_id, async move {
            Ingestor::new(&qdrant, &embedder, opts)
                .ingest_zim(&file, &collection, offset, |p| {
                    set(&progress_jobs, &progress_id, |j| j.progress = p.clone())
                })
                .await
        });
        Ok(id)
    }

    /// Книга Kiwix → файл `<book>.zim` в библиотеке.
    pub fn start_book(&self, book: &str, collection: &str) -> Result<String, StartError> {
        let ok = !book.is_empty()
            && book.len() <= 200
            && book
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && !book.starts_with('.');
        if !ok {
            return Err(StartError::Invalid(format!("invalid book name {book:?}")));
        }
        self.check_book(book)?;
        self.start(&format!("{book}.zim"), collection, 0)
    }

    /// Есть ли файл `<book>.zim`. Нет — ошибка со списком доступных книг.
    pub fn check_book(&self, book: &str) -> Result<(), StartError> {
        if !book.contains('/') && self.library_dir.join(format!("{book}.zim")).is_file() {
            return Ok(());
        }
        let names: Vec<String> = library_zims(&self.library_dir)
            .unwrap_or_default()
            .iter()
            .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .collect();
        Err(StartError::Invalid(format!(
            "unknown book {book:?}; use the `book` field from library_list; available: {}",
            names.join(", ")
        )))
    }

    /// Пере-индексация: все файлы `.zim` библиотеки по очереди, одной задачей.
    pub fn start_all(&self, collection: &str) -> Result<String, StartError> {
        check_collection(collection)?;
        let files = library_zims(&self.library_dir)?;
        if files.is_empty() {
            return Err(StartError::Invalid("no .zim files in library".into()));
        }
        let total = files.len();
        let id = self.register("*", collection, 0, Some(total))?;

        let (qdrant, embedder, opts) = (self.qdrant.clone(), self.embedder.clone(), self.opts);
        let (jobs, job_id, collection) = (self.jobs.clone(), id.clone(), collection.to_string());
        let progress_jobs = jobs.clone();
        let progress_id = job_id.clone();
        spawn_job(jobs, job_id, async move {
            let ingestor = Ingestor::new(&qdrant, &embedder, opts);
            let mut last = IngestProgress::default();
            for (n, file) in files.iter().enumerate() {
                last = ingestor
                    .ingest_zim(file, &collection, 0, |p| {
                        set(&progress_jobs, &progress_id, |j| j.progress = p.clone())
                    })
                    .await?;
                set(&progress_jobs, &progress_id, |j| j.files_done = Some(n + 1));
            }
            Ok(last)
        });
        Ok(id)
    }

    /// Произвольная фоновая задача (курирование D.1) в общем реестре: статус по id,
    /// одна задача за раз. `work` получает `TaskProgress` для обновления прогресса.
    pub fn start_task<F, Fut>(
        &self,
        label: &str,
        collection: &str,
        work: F,
    ) -> Result<String, StartError>
    where
        F: FnOnce(TaskProgress) -> Fut,
        Fut: std::future::Future<Output = Result<IngestProgress, IngestError>> + Send + 'static,
    {
        check_collection(collection)?;
        let id = self.register(label, collection, 0, None)?;
        let progress = TaskProgress {
            jobs: self.jobs.clone(),
            id: id.clone(),
        };
        spawn_job(self.jobs.clone(), id.clone(), work(progress));
        Ok(id)
    }

    /// Идёт ли сейчас задача (очередь автоиндекса ждёт).
    pub fn is_busy(&self) -> bool {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|j| j.state == JobState::Running)
    }

    /// Файл библиотеки (ZIM, Markdown, HTML, PDF; v3 G.2/G.3) → коллекция. Серия `file:<имя>`,
    /// адрес — читалка `/reader/file?name=`. Состояние файла: `indexing` → `indexed`/`failed`.
    pub fn start_file(
        &self,
        files: Arc<crate::files::FileStore>,
        name: &str,
        collection: &str,
    ) -> Result<String, StartError> {
        self.start_file_from(files, name, collection, false)
    }

    /// Как `start_file`; `from_start` — ZIM с нуля, офсет продолжения сброшен.
    pub fn start_file_from(
        &self,
        files: Arc<crate::files::FileStore>,
        name: &str,
        collection: &str,
        from_start: bool,
    ) -> Result<String, StartError> {
        use crate::files::{FileKind, FileState};
        check_collection(collection)?;
        let entry = files
            .get(name)
            .ok_or_else(|| StartError::Invalid(format!("file {name:?} not found")))?;
        if !matches!(
            entry.kind,
            FileKind::Zim | FileKind::Markdown | FileKind::Html | FileKind::Pdf
        ) && !(matches!(entry.kind, FileKind::Audio | FileKind::Video)
            && self.transcribe.is_some())
        {
            return Err(StartError::Invalid(format!(
                "{name:?} cannot be indexed (audio and video need [transcribe] in rustmad.toml)"
            )));
        }
        let transcribe = self.transcribe.clone();
        let transcript = files.transcript_path(name);
        // Файл уже индексируется или удаляется — отказ (проверка и смена под замком).
        let before = files
            .begin(name, FileState::Indexing)
            .map_err(|e| match e {
                crate::files::FileError::Busy => StartError::Busy,
                e => StartError::Invalid(e.to_string()),
            })?;
        // ZIM продолжается с сохранённого офсета: статьи до него уже в индексе.
        let resume = match entry.kind {
            FileKind::Zim if !from_start => crate::ingest::Resume {
                offset: before.resume.unwrap_or(0),
                zim_uuid: before.resume_uuid.clone(),
                articles_failed: before.resume_failed.unwrap_or(0),
            },
            _ => crate::ingest::Resume::default(),
        };
        let offset = resume.offset;
        if from_start {
            let _ = files.set_resume(name, None);
        }
        let id = match self.register(name, collection, offset, None) {
            Ok(id) => id,
            Err(e) => {
                let _ = files.restore(before);
                return Err(e);
            }
        };
        let _ = files.set_state(name, FileState::Indexing, Some(id.clone()), None);
        let path = files.dir().join(name);
        let (qdrant, embedder, opts) = (self.qdrant.clone(), self.embedder.clone(), self.opts);
        let (name, kind, collection) = (name.to_string(), entry.kind, collection.to_string());
        let (progress_jobs, progress_id) = (self.jobs.clone(), id.clone());
        spawn_job(self.jobs.clone(), id.clone(), async move {
            // Паника внутри — ошибка: состояние файла ниже обновится, файл не висит `indexing`.
            let result = catch_panic(async {
                if kind == FileKind::Zim {
                    // Офсет в манифест — не чаще раза в RESUME_EVERY (запись с fsync идёт
                    // на потоке рантайма). Перезапуск повторит не больше ~10 с работы;
                    // при ошибке задачи офсет пишется сразу (ниже).
                    let mut last: Option<std::time::Instant> = None;
                    return Ingestor::new(&qdrant, &embedder, opts)
                        .ingest_zim_resume(&path, &collection, &resume, |p| {
                            set(&progress_jobs, &progress_id, |j| j.progress = p.clone());
                            if last.is_none_or(|t| t.elapsed() >= RESUME_EVERY) {
                                last = Some(std::time::Instant::now());
                                let _ = files.set_resume_chain(
                                    &name,
                                    p.articles_done,
                                    p.zim_uuid.as_deref(),
                                    p.articles_failed,
                                );
                            }
                        })
                        .await;
                }
                let p = path.clone();
                let doc = match (kind, transcribe) {
                    (FileKind::Audio | FileKind::Video, Some(cfg)) => {
                        let title = p
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let saved = transcript;
                        match crate::transcribe::transcribe(&cfg, &p).await {
                            Ok(text) => {
                                // Читалка берёт текст отсюда, а не запускает whisper заново.
                                let stored = saved
                                    .parent()
                                    .map_or(Ok(()), std::fs::create_dir_all)
                                    .and_then(|_| std::fs::write(&saved, &text));
                                match stored {
                                    Ok(()) => Ok((title, text)),
                                    Err(e) => Err(format!("cannot save transcript: {e}")),
                                }
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    _ => tokio::task::spawn_blocking(move || crate::docs::doc_text(&p, kind))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string())),
                };
                let (title, text) = doc.map_err(|msg| IngestError {
                    resume_offset: 0,
                    progress: IngestProgress::default(),
                    cause: crate::ingest::IngestCause::Task(msg),
                })?;
                let url = format!(
                    "/reader/file?name={}",
                    percent_encoding::utf8_percent_encode(&name, crate::library::SEGMENT)
                );
                let article = crate::zim_reader::Article {
                    id: 0,
                    title,
                    url,
                    text,
                };
                let source =
                    crate::ingest::ArticleList::new(&format!("file:{name}"), vec![article]);
                Ingestor::new(&qdrant, &embedder, opts)
                    .ingest_source(Arc::new(source), &collection, 0, |_| {})
                    .await
            })
            .await;
            let mut result = result;
            if let (FileKind::Zim, Err(e)) = (kind, &mut result) {
                save_zim_resume(&files, &name, e);
            }
            match &result {
                Ok(_) => {
                    let _ = files.set_state(&name, FileState::Indexed, None, None);
                }
                // Сбой службы (эмбеддер, Qdrant) — временный: файл остаётся в очереди.
                // Причина в самом файле (нет текста, битый PDF) — `failed`.
                Err(e) if matches!(e.cause, IngestCause::Embed(_) | IngestCause::Qdrant(_)) => {
                    let note = format!("@@srv.t015@@ {}", e.cause);
                    let _ = files.set_state(&name, FileState::New, None, Some(note));
                }
                Err(e) => {
                    let _ =
                        files.set_state(&name, FileState::Failed, None, Some(e.cause.to_string()));
                }
            }
            result
        });
        Ok(id)
    }

    /// Удаляет файл библиотеки в фоне: состояние `deleting`, затем источники файла
    /// из коллекции, затем файл, расшифровка и запись. Сбой — `failed` с причиной,
    /// файл остаётся, удаление можно повторить. Идёт индексация файла — `Busy`.
    /// ZIM: только источники этой версии архива (UUID), другие версии серии остаются.
    pub fn delete_file(
        &self,
        files: Arc<crate::files::FileStore>,
        name: &str,
        collection: &str,
    ) -> Result<(), StartError> {
        use crate::files::{FileKind, FileState};
        check_collection(collection)?;
        let entry = files
            .get(name)
            .ok_or_else(|| StartError::Invalid(format!("file {name:?} not found")))?;
        files
            .begin(name, FileState::Deleting)
            .map_err(|e| match e {
                crate::files::FileError::Busy => StartError::Busy,
                e => StartError::Invalid(e.to_string()),
            })?;
        let (qdrant, embedder, opts) = (self.qdrant.clone(), self.embedder.clone(), self.opts);
        let (name, collection) = (name.to_string(), collection.to_string());
        let path = files.dir().join(&name);
        let translator = self.translator.clone();
        tokio::spawn(async move {
            // Серия и версия ZIM — из заголовка архива. Архив не читается — источники
            // найти нельзя: файл удаляется, возможные сироты в индексе — в журнал.
            let source = match entry.kind {
                FileKind::Zim => tokio::task::spawn_blocking(move || {
                    let r = crate::zim_reader::ZimReader::open(&path).ok()?;
                    let uuid = r.uuid();
                    let series = r.metadata("Name").unwrap_or_else(|| format!("uuid:{uuid}"));
                    Some((series, Some(uuid)))
                })
                .await
                .ok()
                .flatten(),
                _ => Some((format!("file:{name}"), None)),
            };
            let removed = match source {
                Some((series, version)) => Ingestor::new(&qdrant, &embedder, opts)
                    .remove_sources(&collection, &series, version.as_deref())
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                None => {
                    eprintln!(
                        "rustmad-core: delete {name:?}: cannot read ZIM header; index sources kept"
                    );
                    Ok(())
                }
            };
            // Переводы статей книги: их оригинала больше нет (M6). Книга Kiwix — имя файла
            // без `.zim`. Сбой — в журнал: файл и его источники уже не мешают.
            let removed = match (&removed, entry.kind, &translator) {
                (Ok(()), FileKind::Zim, Some(tr)) => {
                    let book = name.strip_suffix(".zim").unwrap_or(&name);
                    let mut r = Ok(());
                    for t in tr.of_book(book) {
                        let series = format!("translation:{}:{}", t.lang, t.key);
                        r = Ingestor::new(&qdrant, &embedder, opts)
                            .remove_sources(&collection, &series, None)
                            .await
                            .map(|_| ())
                            .map_err(|e| e.to_string());
                        if r.is_err() {
                            break;
                        }
                        if let Err(e) = tr.remove(&t) {
                            eprintln!("rustmad-core: delete {name:?}: translation cache: {e}");
                        }
                    }
                    r
                }
                _ => removed,
            };
            let result = removed.and_then(|_| files.remove(&name).map_err(|e| e.to_string()));
            if let Err(e) = result {
                eprintln!("rustmad-core: delete {name:?}: {e}");
                let note = format!("@@srv.t016@@ {e}");
                let _ = files.set_state(&name, FileState::Failed, None, Some(note));
            }
        });
        Ok(())
    }

    /// Индексатор вики для фоновой задачи (владеет своими `Arc`).
    pub fn wiki_indexer(&self) -> WikiIndexer {
        WikiIndexer {
            qdrant: self.qdrant.clone(),
            embedder: self.embedder.clone(),
            opts: self.opts,
        }
    }

    /// Регистрирует задачу. Одновременно идёт только одна.
    fn register(
        &self,
        path: &str,
        collection: &str,
        offset: usize,
        files_total: Option<usize>,
    ) -> Result<String, StartError> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut jobs = self.jobs.lock().unwrap();
        if jobs.values().any(|j| j.state == JobState::Running) {
            return Err(StartError::Busy);
        }
        jobs.insert(
            id.clone(),
            JobStatus {
                id: id.clone(),
                path: path.to_string(),
                collection: collection.to_string(),
                state: JobState::Running,
                progress: IngestProgress {
                    articles_done: offset,
                    ..IngestProgress::default()
                },
                resume_offset: None,
                error: None,
                files_total,
                files_done: files_total.map(|_| 0),
                elapsed_secs: 0,
                eta_secs: None,
                finished_at: None,
                started: Some(std::time::Instant::now()),
                start_offset: offset,
            },
        );
        Ok(id)
    }
}

/// Обновление прогресса задачи из `start_task`.
pub struct TaskProgress {
    jobs: Jobs,
    id: String,
}

impl TaskProgress {
    pub fn set(&self, p: &IngestProgress) {
        set(&self.jobs, &self.id, |j| j.progress = p.clone());
    }
}

/// Снимок вики → коллекция (`Ingestor::ingest_wiki`).
pub struct WikiIndexer {
    qdrant: Arc<Store>,
    embedder: Arc<Embedder>,
    opts: IngestOptions,
}

// Тот же тип ошибки, что у `Ingestor` (см. `ingest.rs`).
#[allow(clippy::result_large_err)]
impl WikiIndexer {
    pub async fn run(
        &self,
        reader: &crate::wiki::WikiReader,
        collection: &str,
    ) -> Result<IngestProgress, IngestError> {
        Ingestor::new(&self.qdrant, &self.embedder, self.opts)
            .ingest_wiki(reader, collection, |_| {})
            .await
    }

    /// Небольшой источник в памяти (перевод E.1) → коллекция.
    pub async fn run_articles(
        &self,
        source: crate::ingest::ArticleList,
        collection: &str,
    ) -> Result<IngestProgress, IngestError> {
        Ingestor::new(&self.qdrant, &self.embedder, self.opts)
            .ingest_source(Arc::new(source), collection, 0, |_| {})
            .await
    }
}

fn check_collection(collection: &str) -> Result<(), StartError> {
    if is_valid_collection_name(collection) {
        Ok(())
    } else {
        Err(StartError::Invalid(format!(
            "invalid collection name {collection:?}"
        )))
    }
}

/// Файлы `.zim` верхнего уровня библиотеки, по имени.
fn library_zims(library_dir: &Path) -> Result<Vec<PathBuf>, StartError> {
    let invalid = || StartError::Invalid("library directory is not available".into());
    let mut files: Vec<PathBuf> = std::fs::read_dir(library_dir)
        .map_err(|_| invalid())?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("zim"))
        })
        .collect();
    files.sort();
    Ok(files)
}

fn set(jobs: &Jobs, id: &str, f: impl FnOnce(&mut JobStatus)) {
    if let Some(j) = jobs.lock().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
        f(j);
    }
}

/// Запускает задачу и записывает итог. Паника задачи даёт `Failed`, а не вечный `Running`.
fn spawn_job(
    jobs: Jobs,
    id: String,
    work: impl std::future::Future<Output = Result<IngestProgress, IngestError>> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        match tokio::spawn(work).await {
            Ok(Ok(p)) => set(&jobs, &id, |j| {
                j.progress = p;
                j.state = JobState::Done;
                j.finished_at = Some(unix_now());
            }),
            Ok(Err(e)) => {
                eprintln!("rustmad-core: ingest job {id}: {e}");
                let msg = public_message(&e.cause);
                set(&jobs, &id, |j| {
                    j.progress = e.progress.clone();
                    j.resume_offset = Some(e.resume_offset);
                    j.error = Some(msg.to_string());
                    j.state = JobState::Failed;
                    j.finished_at = Some(unix_now());
                });
            }
            Err(e) => {
                eprintln!("rustmad-core: ingest job {id} crashed: {e}");
                set(&jobs, &id, |j| {
                    j.error = Some("internal error".to_string());
                    j.state = JobState::Failed;
                    j.finished_at = Some(unix_now());
                });
            }
        }
    })
}

/// Сбой задачи ZIM: офсет — в манифест сразу. Ошибка без офсета (паника — 0, сбой
/// открытия архива — без версии) не откатывает сохранённое назад; офсет ошибки
/// (статус задачи) — сохранённый.
fn save_zim_resume(files: &crate::files::FileStore, name: &str, e: &mut IngestError) {
    let saved = files.get(name);
    let saved_offset = saved.as_ref().and_then(|f| f.resume).unwrap_or(0);
    let saved_uuid = saved.as_ref().and_then(|f| f.resume_uuid.as_deref());
    // Другая версия архива (файл подменили, проход с 0) — её офсет заменяет старый.
    let other_archive =
        e.progress.zim_uuid.is_some() && e.progress.zim_uuid.as_deref() != saved_uuid;
    if e.progress.zim_uuid.is_some() && (e.resume_offset >= saved_offset || other_archive) {
        let _ = files.set_resume_chain(
            name,
            e.resume_offset,
            e.progress.zim_uuid.as_deref(),
            e.progress.articles_failed,
        );
    } else if e.resume_offset > saved_offset {
        // Версия неизвестна: только офсет вперёд (продолжение без очистки).
        let _ = files.set_resume_chain(name, e.resume_offset, None, 0);
    } else {
        e.resume_offset = saved_offset;
    }
}

/// Выполняет задачу; паника превращается в ошибку `internal error`.
/// Так код после задачи (смена состояния файла) выполняется всегда.
// Тот же тип ошибки, что у `Ingestor` (см. `ingest.rs`).
#[allow(clippy::result_large_err)]
pub async fn catch_panic<F>(work: F) -> Result<IngestProgress, IngestError>
where
    F: std::future::Future<Output = Result<IngestProgress, IngestError>>,
{
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(move |cx| {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work.as_mut().poll(cx))) {
            Ok(p) => p,
            Err(_) => std::task::Poll::Ready(Err(IngestError {
                resume_offset: 0,
                progress: IngestProgress::default(),
                cause: IngestCause::Task("internal error".into()),
            })),
        }
    })
    .await
}

/// Сообщение для клиента без внутренних деталей (URL, тела ответов, пути).
fn public_message(cause: &IngestCause) -> &'static str {
    match cause {
        IngestCause::Zim(_) => "cannot read ZIM file",
        IngestCause::Chunk(_) => "invalid chunk options",
        IngestCause::Embed(_) => "embedding provider unavailable",
        IngestCause::Qdrant(crate::qdrant::QdrantError::Migrating) => "@@srv.t017@@",
        IngestCause::Qdrant(_) => "vector store unavailable",
        IngestCause::Wiki(_) => "wiki (sausagewiki) unavailable",
        IngestCause::Task(_) => "task failed: source or model unavailable",
    }
}

/// Путь `rel` внутри `library_dir`: существующий обычный файл `.zim`; ссылки разрешены до проверки.
fn resolve_in_library(library_dir: &Path, rel: &str) -> Result<PathBuf, StartError> {
    let invalid = |m: &str| StartError::Invalid(m.to_string());
    if rel.trim().is_empty() {
        return Err(invalid("path must not be empty"));
    }
    let root = library_dir
        .canonicalize()
        .map_err(|_| invalid("library directory is not available"))?;
    let file = root
        .join(rel)
        .canonicalize()
        .map_err(|_| invalid("file not found in library"))?;
    if !file.starts_with(&root) {
        return Err(invalid("path must be inside the library directory"));
    }
    if !file.is_file() {
        return Err(invalid("path is not a file"));
    }
    let is_zim = file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zim"));
    if !is_zim {
        return Err(invalid("only .zim files are supported"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zim_err(offset: usize, uuid: Option<&str>) -> IngestError {
        IngestError {
            resume_offset: offset,
            progress: IngestProgress {
                zim_uuid: uuid.map(str::to_string),
                ..IngestProgress::default()
            },
            cause: IngestCause::Task("x".into()),
        }
    }

    /// phase-m: паника (офсет 0, без версии) и сбой открытия архива не откатывают
    /// сохранённый офсет; статус задачи показывает сохранённый офсет, а не 0.
    /// Офсет новой версии архива заменяет старый, даже если он меньше.
    #[tokio::test]
    async fn zim_resume_merge_after_error() {
        let dir = std::env::temp_dir().join(format!("rustmad-jobs-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let files = crate::files::FileStore::new(dir.join("lib"), dir.join("files.json"));
        files
            .receive("a.zim", axum::body::Body::from("zim"))
            .await
            .unwrap();
        files.set_resume_chain("a.zim", 500, Some("u1"), 2).unwrap();

        let mut panic = zim_err(0, None);
        save_zim_resume(&files, "a.zim", &mut panic);
        assert_eq!(panic.resume_offset, 500, "статус задачи");
        let f = files.get("a.zim").unwrap();
        assert_eq!(
            (f.resume, f.resume_uuid.as_deref(), f.resume_failed),
            (Some(500), Some("u1"), Some(2))
        );

        let mut ahead = zim_err(600, Some("u1"));
        save_zim_resume(&files, "a.zim", &mut ahead);
        assert_eq!(files.get("a.zim").unwrap().resume, Some(600));

        let mut swapped = zim_err(40, Some("u2"));
        save_zim_resume(&files, "a.zim", &mut swapped);
        let f = files.get("a.zim").unwrap();
        assert_eq!((f.resume, f.resume_uuid.as_deref()), (Some(40), Some("u2")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Индикатор прогресса: оставшееся время по темпу с начала задачи.
    #[test]
    fn eta_from_rate_since_start() {
        // 2 304 статьи за 120 с с нуля, всего 2 163 081 → ≈ 112 540 с осталось.
        assert_eq!(eta_secs(0, 2304, 2_163_081, 120), Some(112_540));
        // Продолжение с офсета 1000: темп считается только по новым статьям.
        assert_eq!(eta_secs(1000, 1100, 2100, 10), Some(100));
        // Нет данных для оценки или всё готово — оценки нет.
        assert_eq!(eta_secs(0, 0, 100, 10), None);
        assert_eq!(eta_secs(0, 50, 100, 0), None);
        assert_eq!(eta_secs(0, 100, 100, 10), None);
    }

    fn running(id: &str) -> Jobs {
        let jobs: Jobs = Arc::new(Mutex::new(HashMap::new()));
        jobs.lock().unwrap().insert(
            id.to_string(),
            JobStatus {
                id: id.to_string(),
                path: "x.zim".into(),
                collection: "c".into(),
                state: JobState::Running,
                progress: IngestProgress::default(),
                resume_offset: None,
                error: None,
                files_total: None,
                files_done: None,
                elapsed_secs: 0,
                eta_secs: None,
                finished_at: None,
                started: None,
                start_offset: 0,
            },
        );
        jobs
    }

    #[tokio::test]
    async fn panicking_job_is_marked_failed() {
        let jobs = running("j");

        spawn_job(jobs.clone(), "j".into(), async { panic!("boom") })
            .await
            .unwrap();

        let j = jobs.lock().unwrap().get("j").cloned().unwrap();
        assert_eq!(j.state, JobState::Failed);
        assert_eq!(j.error.as_deref(), Some("internal error"));
    }
}
