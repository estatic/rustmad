//! v3 G.3: очередь автоиндексирования, ручной запуск индексации файла.

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::autoindex;
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::files::{FileState, FileStore};
use rustmad_core::http::{router, AppState};
use rustmad_core::ingest::IngestOptions;
use rustmad_core::jobs::{IngestService, JobState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OPS: &str = "ops-secret";
const AGENT: &str = "agent-secret";

struct Env {
    state: AppState,
    store: Arc<FileStore>,
    ingest: Arc<IngestService>,
    _embed: MockServer,
    _qdrant: FakeQdrant,
    translations: PathBuf,
}

async fn env(name: &str, auto_index: bool, embed_delay_ms: u64) -> Env {
    env_with(name, auto_index, DelayedEmbeddings(embed_delay_ms)).await
}

async fn env_with(
    name: &str,
    auto_index: bool,
    embeddings: impl wiremock::Respond + 'static,
) -> Env {
    env_opts(
        name,
        auto_index,
        embeddings,
        IngestOptions::default().batch_articles,
    )
    .await
}

async fn env_opts(
    name: &str,
    auto_index: bool,
    embeddings: impl wiremock::Respond + 'static,
    batch_articles: usize,
) -> Env {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("rustmad-autoindex-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
    std::fs::write(
        dir.join("rustmad.toml"),
        format!("qdrant_url = \"http://q\"\nembed_model = \"e\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"m\"\n[ingest]\nauto_index = {auto_index}\n"),
    )
    .unwrap();
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(embeddings)
        .mount(&embed)
        .await;
    let qdrant = FakeQdrant::start().await;
    let cfg = ProviderCfg {
        base_url: embed.uri(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "e").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let translations = dir.join("translations");
    let ingest = Arc::new(
        IngestService::new(
            QdrantClient::new(&qdrant.uri()).into(),
            Arc::new(embedder),
            dir.join("library"),
            IngestOptions {
                dim: DIM as u64,
                batch_articles,
                ..IngestOptions::default()
            },
        )
        .with_translator(Arc::new(rustmad_core::translate::Translator::new(
            &cfg,
            translations.clone(),
        ))),
    );
    let store = Arc::new(FileStore::new(dir.join("library"), dir.join("files.json")));
    let search = SearchService::new(QdrantClient::new(&qdrant.uri()), Embedder::new(&cfg, "e"));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_ops_token(Some(OPS.into()))
        .with_agent_ops_token(Some(AGENT.into()))
        .with_ingest(ingest.clone())
        .with_files(store.clone())
        .with_config_path(dir.join("rustmad.toml"));
    Env {
        state,
        store,
        ingest,
        _embed: embed,
        _qdrant: qdrant,
        translations,
    }
}

struct DelayedEmbeddings(u64);

impl wiremock::Respond for DelayedEmbeddings {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        FakeEmbeddings
            .respond(req)
            .set_delay(Duration::from_millis(self.0))
    }
}

async fn put(store: &FileStore, name: &str, body: Vec<u8>) {
    store
        .receive(name, axum::body::Body::from(body))
        .await
        .unwrap();
    // Время загрузки — в секундах: порядок очереди должен быть виден.
    tokio::time::sleep(Duration::from_millis(1100)).await;
}

async fn wait(ingest: &IngestService, id: &str) -> JobState {
    for _ in 0..300 {
        let s = ingest.status(id).unwrap();
        if s.state != JobState::Running {
            return s.state;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("job {id} still running");
}

fn zim_bytes() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim"),
    )
    .unwrap()
}

#[tokio::test]
async fn auto_index_on_starts_next_new_file() {
    let e = env("on", true, 0).await;
    put(&e.store, "first.md", b"# A\n\nalpha".to_vec()).await;
    put(&e.store, "second.md", b"# B\n\nbeta".to_vec()).await;
    let id = autoindex::tick(&e.state)
        .await
        .expect("очередь запускает файл");
    assert_eq!(
        e.store.get("first.md").unwrap().state,
        FileState::Indexing,
        "старший первым"
    );
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    assert_eq!(e.store.get("first.md").unwrap().state, FileState::Indexed);
    let id = autoindex::tick(&e.state).await.unwrap();
    wait(&e.ingest, &id).await;
    assert_eq!(e.store.get("second.md").unwrap().state, FileState::Indexed);
    assert!(autoindex::tick(&e.state).await.is_none(), "очередь пуста");
}

#[tokio::test]
async fn auto_index_off_keeps_file_listed() {
    let e = env("off", false, 0).await;
    put(&e.store, "a.md", b"text".to_vec()).await;
    assert!(autoindex::tick(&e.state).await.is_none());
    assert_eq!(e.store.get("a.md").unwrap().state, FileState::New);
}

#[tokio::test]
async fn busy_keeps_queue() {
    let e = env("busy", true, 600).await;
    put(&e.store, "a.md", b"# A\n\nalpha".to_vec()).await;
    put(&e.store, "b.md", b"# B\n\nbeta".to_vec()).await;
    let id = autoindex::tick(&e.state).await.unwrap();
    assert!(
        autoindex::tick(&e.state).await.is_none(),
        "идёт задача — ждать"
    );
    assert_eq!(e.store.get("b.md").unwrap().state, FileState::New);
    wait(&e.ingest, &id).await;
}

#[tokio::test]
async fn zim_file_indexes_via_queue() {
    let e = env("zim", true, 0).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    let id = autoindex::tick(&e.state).await.unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    assert_eq!(e.store.get("books.zim").unwrap().state, FileState::Indexed);
}

#[tokio::test]
async fn manual_index_button_starts_job() {
    let e = env("manual", false, 0).await;
    put(&e.store, "doc.md", b"# D\n\ntext".to_vec()).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let st = e.state.clone();
    tokio::spawn(async move { axum::serve(listener, router(st)).await.unwrap() });
    let post = |token: &'static str, name: &'static str| async move {
        reqwest::Client::new()
            .post(format!("http://{addr}/ops/files/{name}/index"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    };
    assert_eq!(post(AGENT, "doc.md").await.status().as_u16(), 401);
    assert_eq!(post(OPS, "nope.md").await.status().as_u16(), 404);
    let r = post(OPS, "doc.md").await;
    assert_eq!(r.status().as_u16(), 202);
    let v: serde_json::Value = r.json().await.unwrap();
    wait(&e.ingest, v["job_id"].as_str().unwrap()).await;
    assert_eq!(e.store.get("doc.md").unwrap().state, FileState::Indexed);
}

/// Файл, который нельзя индексировать (аудио без расшифровки), не стопорит очередь:
/// он получает `failed` с причиной, очередь берёт следующий.
#[tokio::test]
async fn unindexable_file_fails_and_queue_moves_on() {
    let e = env("stuck", true, 0).await;
    put(&e.store, "talk.mp3", b"mp3".to_vec()).await;
    put(&e.store, "doc.md", b"# D\n\ntext".to_vec()).await;
    let id = autoindex::tick(&e.state)
        .await
        .expect("берёт следующий файл");
    let a = e.store.get("talk.mp3").unwrap();
    assert_eq!(a.state, FileState::Failed);
    assert!(a.error.unwrap().contains("transcribe"));
    wait(&e.ingest, &id).await;
    assert_eq!(e.store.get("doc.md").unwrap().state, FileState::Indexed);
}

/// Ревью v3 I2: временный сбой (эмбеддер недоступен) не делает файл `failed` навсегда:
/// файл остаётся `new` с пометкой, очередь повторит его позже.
#[tokio::test]
async fn transient_failure_keeps_file_queued() {
    let e = env_with("transient", true, ResponseTemplate::new(503)).await;
    put(&e.store, "a.md", b"# A\n\nalpha".to_vec()).await;
    let id = autoindex::tick(&e.state).await.unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Failed);
    let f = e.store.get("a.md").unwrap();
    assert_eq!(f.state, FileState::New, "{f:?}");
    assert!(rustmad_core::i18n::localize(
        rustmad_core::i18n::Lang::Ru,
        &f.error.unwrap(),
        rustmad_core::i18n::Esc::Html
    )
    .contains("повтор"));
    // Постоянная причина (PDF без текста) — по-прежнему `failed` (см. tests/docs.rs).
}

/// Эмбеддер отвечает `ok` раз, потом 503.
struct FailAfter(std::sync::atomic::AtomicUsize, usize);

impl wiremock::Respond for FailAfter {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if n < self.1 {
            FakeEmbeddings.respond(req)
        } else {
            ResponseTemplate::new(503)
        }
    }
}

/// ZIM: офсет записывается в манифест по ходу задачи. После сбоя файл ждёт с этим офсетом.
#[tokio::test]
async fn zim_job_saves_resume_offset() {
    let e = env_opts("resume-save", true, FailAfter(Default::default(), 2), 1).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    let id = autoindex::tick(&e.state).await.unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Failed);
    let job = e.ingest.status(&id).unwrap();
    let f = e.store.get("books.zim").unwrap();
    assert_eq!(f.state, FileState::New, "{f:?}");
    assert!(f.resume.unwrap() > 0, "{f:?}");
    assert_eq!(f.resume, job.resume_offset);
}

/// Ревью phase-g I1: автоиндекс выключен — временный сбой с офсетом не повторяется
/// каждые 10 с. Без автоиндекса продолжаются только файлы, прерванные перезапуском.
#[tokio::test]
async fn auto_index_off_does_not_retry_transient_failure() {
    let e = env_opts("resume-off", false, FailAfter(Default::default(), 2), 1).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    let id = autoindex::index_file(&e.state, "books.zim").unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Failed);
    let f = e.store.get("books.zim").unwrap();
    assert_eq!(f.state, FileState::New);
    assert!(f.resume.is_some(), "{f:?}");
    assert!(
        autoindex::tick(&e.state).await.is_none(),
        "ждёт ручного запуска"
    );
}

/// Прерванный перезапуском файл продолжается с офсета, даже если автоиндекс выключен.
/// Готово — офсет очищен.
#[tokio::test]
async fn interrupted_zim_resumes_from_offset() {
    let e = env("resume-run", false, 0).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    e.store
        .set_state("books.zim", FileState::Indexing, Some("old".into()), None)
        .unwrap();
    e.store.set_resume("books.zim", Some(1)).unwrap();
    assert_eq!(e.store.reset_indexing().unwrap(), 1);
    let id = autoindex::tick(&e.state)
        .await
        .expect("прерванный файл перезапускается");
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    let job = e.ingest.status(&id).unwrap();
    assert_eq!(
        job.progress.cleanup,
        rustmad_core::ingest::CleanupStatus::SkippedPartialPass,
        "проход начат с офсета"
    );
    let f = e.store.get("books.zim").unwrap();
    assert_eq!((f.state, f.resume), (FileState::Indexed, None));
}

/// Серии источников всех точек коллекции.
fn series_in_index(e: &Env) -> Vec<String> {
    let mut out: Vec<String> = e
        ._qdrant
        .points(rustmad_core::search::DEFAULT_COLLECTION)
        .iter()
        .flat_map(|(_, p)| p["sources"].as_array().cloned().unwrap_or_default())
        .filter_map(|s| s["series"].as_str().map(str::to_string))
        .collect();
    out.sort();
    out.dedup();
    out
}

async fn index_now(e: &Env, name: &str) {
    let id = autoindex::index_file(&e.state, name).unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
}

/// Ждёт, пока запись файла исчезнет из списка (удаление идёт в фоне).
async fn gone(e: &Env, name: &str) {
    for _ in 0..300 {
        match e.store.get(name) {
            None => return,
            Some(f) if f.state == FileState::Failed => panic!("удаление не удалось: {f:?}"),
            _ => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    panic!("{name} всё ещё в списке");
}

/// Удаление документа: файл, запись и его источники в индексе. Общий фрагмент
/// другого файла остаётся в индексе с источником этого файла.
#[tokio::test]
async fn delete_doc_removes_file_and_its_sources() {
    let e = env("del-doc", false, 0).await;
    put(
        &e.store,
        "a.md",
        b"# A\n\nshared text\n\nonly in a".to_vec(),
    )
    .await;
    put(
        &e.store,
        "b.md",
        b"# A\n\nshared text\n\nonly in a".to_vec(),
    )
    .await;
    index_now(&e, "a.md").await;
    index_now(&e, "b.md").await;
    assert_eq!(series_in_index(&e), ["file:a.md", "file:b.md"]);
    e.ingest
        .delete_file(
            e.store.clone(),
            "a.md",
            rustmad_core::search::DEFAULT_COLLECTION,
        )
        .unwrap();
    gone(&e, "a.md").await;
    assert_eq!(series_in_index(&e), ["file:b.md"]);
    assert!(!e.store.dir().join("a.md").exists());
    assert!(e.store.dir().join("b.md").exists());
}

/// Удаление ZIM: источники этой версии архива уходят из индекса.
#[tokio::test]
async fn delete_zim_removes_its_sources() {
    let e = env("del-zim", false, 0).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    index_now(&e, "books.zim").await;
    assert!(!series_in_index(&e).is_empty());
    e.ingest
        .delete_file(
            e.store.clone(),
            "books.zim",
            rustmad_core::search::DEFAULT_COLLECTION,
        )
        .unwrap();
    gone(&e, "books.zim").await;
    assert!(series_in_index(&e).is_empty(), "{:?}", series_in_index(&e));
    assert!(e
        ._qdrant
        .points(rustmad_core::search::DEFAULT_COLLECTION)
        .is_empty());
    assert!(!e.store.dir().join("books.zim").exists());
}

/// Перевод статьи книги `book`: кэш на диске и серия в индексе (как после ops_translate).
async fn add_translation(e: &Env, book: &str) -> PathBuf {
    use rustmad_core::translate::{self, Translation};
    let source = translate::zim_source(book, "A/Page");
    let t = Translation {
        key: translate::cache_key(&source),
        source,
        lang: "en".into(),
        title: "Page".into(),
        text: format!("Translated page of {book}."),
        model: "m".into(),
        source_hash: "h".into(),
    };
    let file = e.translations.join("en").join(format!("{}.json", t.key));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, serde_json::to_vec(&t).unwrap()).unwrap();
    let cfg = ProviderCfg {
        base_url: e._embed.uri(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let q = rustmad_core::store::Store::from(QdrantClient::new(&e._qdrant.uri()));
    let emb = Embedder::new(&cfg, "e");
    let o = IngestOptions {
        dim: DIM as u64,
        ..IngestOptions::default()
    };
    rustmad_core::ingest::Ingestor::new(&q, &emb, o)
        .ingest_source(
            Arc::new(translate::articles(&t)),
            rustmad_core::search::DEFAULT_COLLECTION,
            0,
            |_| {},
        )
        .await
        .unwrap();
    file
}

/// phase-m M6: удаление ZIM убирает и переводы статей этой книги (индекс и кэш).
/// Переводы других книг остаются.
#[tokio::test]
async fn delete_zim_removes_translations_of_its_book() {
    let e = env("del-tr", false, 0).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    let mine = add_translation(&e, "books").await;
    let other = add_translation(&e, "other_book").await;
    assert_eq!(series_in_index(&e).len(), 2);
    e.ingest
        .delete_file(
            e.store.clone(),
            "books.zim",
            rustmad_core::search::DEFAULT_COLLECTION,
        )
        .unwrap();
    gone(&e, "books.zim").await;
    let left = series_in_index(&e);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(!mine.exists(), "кэш перевода удалён");
    assert!(other.exists());
}

/// Файл, который сейчас индексируется, удалить нельзя.
#[tokio::test]
async fn delete_refuses_file_being_indexed() {
    let e = env("del-busy", false, 0).await;
    put(&e.store, "a.md", b"x".to_vec()).await;
    e.store
        .set_state("a.md", FileState::Indexing, Some("j".into()), None)
        .unwrap();
    let r = e.ingest.delete_file(
        e.store.clone(),
        "a.md",
        rustmad_core::search::DEFAULT_COLLECTION,
    );
    assert_eq!(r, Err(rustmad_core::jobs::StartError::Busy));
    assert!(e.store.dir().join("a.md").exists());
}

/// `DELETE /ops/files/{name}`: только человек; нет файла — 404; идёт индексация — 409.
#[tokio::test]
async fn delete_route() {
    let e = env("del-http", false, 0).await;
    put(&e.store, "doc.md", b"# D\n\ntext".to_vec()).await;
    put(&e.store, "busy.md", b"x".to_vec()).await;
    e.store
        .set_state("busy.md", FileState::Indexing, Some("j".into()), None)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let st = e.state.clone();
    tokio::spawn(async move { axum::serve(listener, router(st)).await.unwrap() });
    let del = |token: &'static str, name: &'static str| async move {
        reqwest::Client::new()
            .delete(format!("http://{addr}/ops/files/{name}"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    assert_eq!(del(AGENT, "doc.md").await, 401);
    assert_eq!(del(OPS, "nope.md").await, 404);
    assert_eq!(del(OPS, "busy.md").await, 409);
    assert_eq!(del(OPS, "doc.md").await, 202);
    gone(&e, "doc.md").await;
}

/// Ревью phase-h I2: файл в состоянии `deleting` нельзя начать индексировать.
#[tokio::test]
async fn index_refuses_file_being_deleted() {
    let e = env("del-index", false, 0).await;
    put(&e.store, "a.md", b"x".to_vec()).await;
    e.store
        .set_state("a.md", FileState::Deleting, None, None)
        .unwrap();
    assert_eq!(
        autoindex::index_file(&e.state, "a.md"),
        Err(rustmad_core::jobs::StartError::Busy)
    );
    assert_eq!(e.store.get("a.md").unwrap().state, FileState::Deleting);
}

/// Ревью phase-h I1: удаление и индексация меняют `sources` общих точек.
/// Обе операции берут общий замок источников: пока он занят, индекс не меняется.
#[tokio::test]
async fn delete_waits_for_sources_lock() {
    let e = env("lock-del", false, 0).await;
    put(&e.store, "a.md", b"# A\n\nalpha".to_vec()).await;
    index_now(&e, "a.md").await;
    let held = rustmad_core::ingest::sources_lock().lock().await;
    e.ingest
        .delete_file(
            e.store.clone(),
            "a.md",
            rustmad_core::search::DEFAULT_COLLECTION,
        )
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(series_in_index(&e), ["file:a.md"], "удаление ждёт замок");
    drop(held);
    gone(&e, "a.md").await;
    assert!(series_in_index(&e).is_empty());
}

#[tokio::test]
async fn indexing_waits_for_sources_lock() {
    let e = env("lock-idx", false, 0).await;
    put(&e.store, "a.md", b"# A\n\nalpha".to_vec()).await;
    let held = rustmad_core::ingest::sources_lock().lock().await;
    let id = autoindex::index_file(&e.state, "a.md").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(series_in_index(&e).is_empty(), "индексация ждёт замок");
    drop(held);
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    assert_eq!(series_in_index(&e), ["file:a.md"]);
}

/// Паника в задаче файла — обычная ошибка: файл получает `failed`, а не висит `indexing`.
#[tokio::test]
async fn panic_becomes_error() {
    let r = rustmad_core::jobs::catch_panic(async {
        panic!("boom");
        #[allow(unreachable_code)]
        Ok(rustmad_core::ingest::IngestProgress::default())
    })
    .await;
    let e = r.unwrap_err();
    assert!(
        e.cause.to_string().contains("internal error"),
        "{}",
        e.cause
    );
    let ok = rustmad_core::jobs::catch_panic(async {
        Ok(rustmad_core::ingest::IngestProgress::default())
    })
    .await;
    assert!(ok.is_ok());
}

/// Ревью phase-j I1: запуск «с начала» сбрасывает офсет — полный проход делает очистку.
#[tokio::test]
async fn index_from_start_ignores_resume_offset() {
    let e = env("from-start", false, 0).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    e.store
        .set_state("books.zim", FileState::Failed, None, Some("x".into()))
        .unwrap();
    e.store.set_resume("books.zim", Some(1)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let st = e.state.clone();
    tokio::spawn(async move { axum::serve(listener, router(st)).await.unwrap() });
    let r = reqwest::Client::new()
        .post(format!(
            "http://{addr}/ops/files/books.zim/index?from_start=1"
        ))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 202);
    let v: serde_json::Value = r.json().await.unwrap();
    let id = v["job_id"].as_str().unwrap().to_string();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    let job = e.ingest.status(&id).unwrap();
    assert_ne!(
        job.progress.cleanup,
        rustmad_core::ingest::CleanupStatus::SkippedPartialPass,
        "проход с нуля"
    );
    assert_eq!(e.store.get("books.zim").unwrap().resume, None);
}

/// Эмбеддер с бюджетом запросов: бюджет исчерпан — `503`. Бюджет можно пополнить.
#[derive(Clone)]
struct Budget(Arc<std::sync::atomic::AtomicIsize>);

impl wiremock::Respond for Budget {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        if self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            FakeEmbeddings.respond(req)
        } else {
            ResponseTemplate::new(503)
        }
    }
}

/// phase-m: сбой → продолжение тем же архивом. Манифест хранит UUID архива; в конце
/// цепочки очистка выполняется (а не «проход с офсета»).
#[tokio::test]
async fn resumed_zim_chain_saves_uuid_and_is_not_partial() {
    let budget = Arc::new(std::sync::atomic::AtomicIsize::new(2));
    let e = env_opts("chain", false, Budget(budget.clone()), 1).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    // Первые пачки проходят, потом эмбеддер падает.
    let id = autoindex::index_file(&e.state, "books.zim").unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Failed);
    let f = e.store.get("books.zim").unwrap();
    assert!(f.resume.unwrap() > 0 && f.resume_uuid.is_some(), "{f:?}");
    budget.store(isize::MAX / 2, std::sync::atomic::Ordering::SeqCst);
    let id = autoindex::index_file(&e.state, "books.zim").unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    let job = e.ingest.status(&id).unwrap();
    assert_ne!(
        job.progress.cleanup,
        rustmad_core::ingest::CleanupStatus::SkippedPartialPass
    );
    let f = e.store.get("books.zim").unwrap();
    assert_eq!(
        (f.state, f.resume, f.resume_uuid),
        (FileState::Indexed, None, None)
    );
}

/// phase-m: офсет от другого архива (файл подменили вручную) — проход с 0.
#[tokio::test]
async fn resume_offset_of_other_archive_is_ignored() {
    let e = env("swapped", false, 0).await;
    put(&e.store, "books.zim", zim_bytes()).await;
    e.store
        .set_resume_chain("books.zim", 1, Some("00000000-other-uuid"), 0)
        .unwrap();
    let id = autoindex::index_file(&e.state, "books.zim").unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    let job = e.ingest.status(&id).unwrap();
    assert_ne!(
        job.progress.cleanup,
        rustmad_core::ingest::CleanupStatus::SkippedPartialPass,
        "проход с 0"
    );
}

/// Файл импорта с мержем индексируется и без автоиндексации: иначе следующий
/// мерж не увидит его фрагменты.
#[tokio::test]
async fn autoindex_tick_takes_force_index_file_when_auto_off() {
    let e = env("force", false, 0).await;
    put(&e.store, "web-a.md", b"# A\n\nalpha".to_vec()).await;
    put(&e.store, "plain.md", b"# P\n\nbeta".to_vec()).await;
    e.store.set_force_index("web-a.md").unwrap();
    assert!(e.store.get("web-a.md").unwrap().force_index);
    let id = autoindex::tick(&e.state)
        .await
        .expect("force_index file starts");
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    assert_eq!(e.store.get("web-a.md").unwrap().state, FileState::Indexed);
    assert!(autoindex::tick(&e.state).await.is_none(), "plain.md waits");
    assert_eq!(e.store.get("plain.md").unwrap().state, FileState::New);
}
