//! v3 G.2: текст документов (Markdown, HTML, PDF), индексация файла и читалка `/reader/file`.

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::docs::{doc_text, DocError};
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::files::{FileKind, FileState, FileStore};
use rustmad_core::http::{router, AppState};
use rustmad_core::ingest::IngestOptions;
use rustmad_core::jobs::{IngestService, JobState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer};

const MD: &str = "# Заголовок\n\n- пункт **жирный**\n> цитата\nСм. [ссылка](http://x.example) и ![рис](a.png).\n```\nlet code = 1;\n```\n";

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rustmad-docs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
    dir
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn md_text_drops_markup() {
    let dir = tmp("md");
    let p = dir.join("library/n.md");
    std::fs::write(&p, MD).unwrap();
    let (title, text) = doc_text(&p, FileKind::Markdown).unwrap();
    assert_eq!(title, "Заголовок");
    for want in ["пункт жирный", "цитата", "ссылка", "рис", "let code = 1;"]
    {
        assert!(text.contains(want), "нет {want:?}: {text}");
    }
    for bad in ["**", "http://x.example", "a.png", "```", "# ", "> "] {
        assert!(!text.contains(bad), "осталось {bad:?}: {text}");
    }
    // Без заголовка `# ` — имя файла без расширения.
    std::fs::write(&p, "просто текст").unwrap();
    assert_eq!(doc_text(&p, FileKind::Markdown).unwrap().0, "n");
}

#[test]
fn html_text_is_clean() {
    let dir = tmp("html");
    let p = dir.join("library/p.html");
    std::fs::write(
        &p,
        "<html><head><title>Страница</title></head><body><p>Текст &amp; смысл</p><script>evil()</script></body></html>",
    )
    .unwrap();
    let (title, text) = doc_text(&p, FileKind::Html).unwrap();
    assert_eq!(title, "Страница");
    assert!(text.contains("Текст & смысл"), "{text}");
    assert!(!text.contains("evil()"), "{text}");
}

#[test]
fn pdf_text_extracted() {
    let (title, text) = doc_text(&fixture("doc.pdf"), FileKind::Pdf).unwrap();
    assert_eq!(title, "doc");
    assert!(text.contains("Hello rustmad"), "{text}");
}

#[test]
fn pdf_without_text_fails() {
    let r = doc_text(&fixture("empty.pdf"), FileKind::Pdf);
    assert!(matches!(r, Err(DocError::NoText)), "{r:?}");
}

#[test]
fn media_is_not_a_document() {
    let r = doc_text(&fixture("doc.pdf"), FileKind::Audio);
    assert!(matches!(r, Err(DocError::Unsupported)), "{r:?}");
}

struct Env {
    dir: PathBuf,
    store: Arc<FileStore>,
    ingest: Arc<IngestService>,
    qdrant: FakeQdrant,
    _embed: MockServer,
}

async fn env(name: &str) -> Env {
    let dir = tmp(name);
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(FakeEmbeddings)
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
    let ingest = IngestService::new(
        QdrantClient::new(&qdrant.uri()).into(),
        Arc::new(embedder),
        dir.join("library"),
        IngestOptions {
            dim: DIM as u64,
            ..IngestOptions::default()
        },
    );
    let store = Arc::new(FileStore::new(dir.join("library"), dir.join("files.json")));
    Env {
        dir,
        store,
        ingest: Arc::new(ingest),
        qdrant,
        _embed: embed,
    }
}

async fn wait(ingest: &IngestService, id: &str) -> JobState {
    for _ in 0..200 {
        let s = ingest.status(id).unwrap();
        if s.state != JobState::Running {
            return s.state;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("job {id} still running");
}

#[tokio::test]
async fn file_job_indexes_and_marks_state() {
    let e = env("job").await;
    e.store
        .receive("doc.md", axum::body::Body::from(MD))
        .await
        .unwrap();
    let id = e
        .ingest
        .start_file(e.store.clone(), "doc.md", "library")
        .unwrap();
    assert_eq!(e.store.get("doc.md").unwrap().state, FileState::Indexing);
    assert_eq!(wait(&e.ingest, &id).await, JobState::Done);
    let f = e.store.get("doc.md").unwrap();
    assert_eq!((f.state, f.error), (FileState::Indexed, None));
    let points = e.qdrant.points("library");
    assert!(!points.is_empty());
    let src = &points[0].1["sources"][0];
    assert_eq!(src["series"], "file:doc.md", "{src}");
    assert_eq!(src["url"], "/reader/file?name=doc.md", "{src}");
    assert_eq!(src["title"], "Заголовок", "{src}");
}

#[tokio::test]
async fn failed_file_job_marks_failed_with_reason() {
    let e = env("fail").await;
    std::fs::copy(fixture("empty.pdf"), e.dir.join("library/empty.pdf")).unwrap();
    e.store
        .receive(
            "scan.pdf",
            axum::body::Body::from(std::fs::read(fixture("empty.pdf")).unwrap()),
        )
        .await
        .unwrap();
    let id = e
        .ingest
        .start_file(e.store.clone(), "scan.pdf", "library")
        .unwrap();
    assert_eq!(wait(&e.ingest, &id).await, JobState::Failed);
    let f = e.store.get("scan.pdf").unwrap();
    assert_eq!(f.state, FileState::Failed);
    assert!(f.error.unwrap().contains("в PDF нет текста"));
    // Неизвестный файл и ZIM — не документ.
    assert!(e
        .ingest
        .start_file(e.store.clone(), "nope.md", "library")
        .is_err());
}

#[tokio::test]
async fn reader_file_shows_text_and_rejects_traversal() {
    let e = env("reader").await;
    e.store
        .receive("doc.md", axum::body::Body::from(MD))
        .await
        .unwrap();
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_files(e.store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let get = |q: &str| {
        let url = format!("http://{addr}/reader/file?{q}");
        async move {
            let r = reqwest::get(url).await.unwrap();
            (r.status().as_u16(), r.text().await.unwrap())
        }
    };
    // Не проиндексированный файл не читается публично.
    assert_eq!(get("name=doc.md").await.0, 404);
    e.store
        .set_state("doc.md", FileState::Indexed, None, None)
        .unwrap();
    let (s, html) = get("name=doc.md").await;
    assert_eq!(s, 200, "читалка публична: {html}");
    assert!(html.contains("<h1>Заголовок</h1>"), "{html}");
    assert!(html.contains("пункт жирный"), "{html}");
    assert_eq!(get("name=..%2Ffiles.json").await.0, 400);
    assert_eq!(get("name=nope.md").await.0, 404);
}

/// Ревью v3 I1: у аудио и видео читалка берёт сохранённую расшифровку — размер самого
/// медиафайла (часто > 50 МиБ) не мешает.
#[tokio::test]
async fn reader_opens_large_media_transcript() {
    let e = env("bigmedia").await;
    e.store
        .receive(
            "lecture.mp4",
            axum::body::Body::from(vec![0u8; 60 * 1024 * 1024]),
        )
        .await
        .unwrap();
    let t = e.store.transcript_path("lecture.mp4");
    std::fs::create_dir_all(t.parent().unwrap()).unwrap();
    std::fs::write(&t, "Текст лекции.").unwrap();
    e.store
        .set_state("lecture.mp4", FileState::Indexed, None, None)
        .unwrap();
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_files(e.store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let r = reqwest::get(format!("http://{addr}/reader/file?name=lecture.mp4"))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert!(r.text().await.unwrap().contains("Текст лекции."));
}
