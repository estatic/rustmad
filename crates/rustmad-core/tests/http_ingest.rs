mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::http::{router, AppState};
use rustmad_core::ingest::IngestOptions;
use rustmad_core::jobs::IngestService;
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

const FIXTURE: &str = "wikibooks_be_all_nopic_2017-02.zim";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn embedder(url: &str) -> Arc<Embedder> {
    let cfg = ProviderCfg {
        base_url: url.to_string(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    Arc::new(Embedder::new(&cfg, "e").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    }))
}

async fn spawn(embed_url: &str, qdrant_url: &str, library: &Path, token: Option<&str>) -> String {
    let opts = IngestOptions {
        dim: DIM as u64,
        batch_articles: 10,
        embed_batch: 16,
        ..IngestOptions::default()
    };
    let ingest = IngestService::new(
        QdrantClient::new(qdrant_url).into(),
        embedder(embed_url),
        library.to_path_buf(),
        opts,
    );
    let cfg = ProviderCfg {
        base_url: embed_url.to_string(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(QdrantClient::new(qdrant_url), Embedder::new(&cfg, "e"));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ingest(Arc::new(ingest))
        .with_api_token(token.map(str::to_string));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn post(app: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{app}/ingest"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

async fn status(app: &str, id: &str) -> (u16, Value) {
    let r = reqwest::get(format!("{app}/ingest/{id}")).await.unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

/// Ждёт конца задачи (done/failed), не дольше 15 с.
async fn wait_finished(app: &str, id: &str) -> Value {
    for _ in 0..300 {
        let (_, body) = status(app, id).await;
        if body["state"] == "done" || body["state"] == "failed" {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job {id} did not finish");
}

async fn embed_ok() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(FakeEmbeddings)
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn ingest_endpoint_starts_job() {
    let embed = embed_ok().await;
    let qdrant = FakeQdrant::start().await;
    let app = spawn(&embed.uri(), &qdrant.uri(), &fixtures_dir(), None).await;

    let (code, body) = post(&app, json!({"path": FIXTURE, "collection": "books"})).await;

    assert_eq!(code, 202, "{body}");
    let id = body["job_id"].as_str().unwrap().to_string();
    let done = wait_finished(&app, &id).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["progress"]["articles_done"], 66);
    assert_eq!(done["progress"]["articles_total"], 66);
    assert_eq!(done["collection"], "books");
    assert!(qdrant.upserted() > 0);
}

#[tokio::test]
async fn paths_outside_library_or_not_zim_are_rejected() {
    let embed = embed_ok().await;
    let qdrant = FakeQdrant::start().await;
    let lib =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("lib-{}", std::process::id()));
    std::fs::create_dir_all(&lib).unwrap();
    let link = lib.join("escape.zim");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink("/etc/hostname", &link).unwrap();
    std::fs::write(lib.join("notes.txt"), "x").unwrap();
    std::fs::copy(fixtures_dir().join(FIXTURE), lib.join("ok.zim")).unwrap();
    let app = spawn(&embed.uri(), &qdrant.uri(), &lib, None).await;

    for path in [
        "",
        "../Cargo.toml",
        "/etc/passwd",
        "missing.zim",
        "notes.txt",
        "escape.zim",
        "..",
        ".",
    ] {
        let (code, body) = post(&app, json!({"path": path, "collection": "books"})).await;
        assert_eq!(code, 400, "path {path:?} → {body}");
        assert!(body["error"].is_string());
    }
    let (code, body) = post(&app, json!({"path": "ok.zim", "collection": "../x"})).await;
    assert_eq!(code, 400, "{body}");
    assert!(embed.received_requests().await.unwrap().is_empty());
    assert_eq!(qdrant.upserted(), 0);
}

#[tokio::test]
async fn second_job_while_running_is_409() {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(FakeEmbeddings)
        .mount(&embed)
        .await;
    let slow = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_json(json!({"data": []})),
        )
        .mount(&slow)
        .await;
    let qdrant = FakeQdrant::start().await;
    let app = spawn(&slow.uri(), &qdrant.uri(), &fixtures_dir(), None).await;

    let (c1, b1) = post(&app, json!({"path": FIXTURE, "collection": "books"})).await;
    let (c2, b2) = post(&app, json!({"path": FIXTURE, "collection": "books"})).await;

    assert_eq!(c1, 202, "{b1}");
    assert_eq!(c2, 409, "{b2}");
    let id = b1["job_id"].as_str().unwrap();
    wait_finished(&app, id).await;
    let (c3, _) = post(&app, json!({"path": FIXTURE, "collection": "books"})).await;
    assert_eq!(
        c3, 202,
        "a new job is accepted after the previous one finished"
    );
    drop(embed);
}

#[tokio::test]
async fn failed_job_reports_resume_offset_without_leaking_details() {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500).set_body_string("secret-detail"))
        .mount(&embed)
        .await;
    let qdrant = FakeQdrant::start().await;
    let app = spawn(&embed.uri(), &qdrant.uri(), &fixtures_dir(), None).await;

    let (_, body) = post(
        &app,
        json!({"path": FIXTURE, "collection": "books", "offset": 20}),
    )
    .await;
    let done = wait_finished(&app, body["job_id"].as_str().unwrap()).await;

    assert_eq!(done["state"], "failed");
    assert_eq!(done["resume_offset"], 20);
    assert_eq!(done["error"], "embedding provider unavailable");
    assert!(
        !done.to_string().contains("secret-detail") && !done.to_string().contains(&embed.uri())
    );
}

#[tokio::test]
async fn unknown_job_is_404() {
    let embed = embed_ok().await;
    let qdrant = FakeQdrant::start().await;
    let app = spawn(&embed.uri(), &qdrant.uri(), &fixtures_dir(), None).await;

    let (code, body) = status(&app, "no-such-job").await;

    assert_eq!(code, 404, "{body}");
}

#[tokio::test]
async fn ingest_requires_token_when_set() {
    let embed = embed_ok().await;
    let qdrant = FakeQdrant::start().await;
    let app = spawn(&embed.uri(), &qdrant.uri(), &fixtures_dir(), Some("t0ken")).await;

    let (code, _) = post(&app, json!({"path": FIXTURE, "collection": "books"})).await;

    assert_eq!(code, 401);
    assert_eq!(qdrant.upserted(), 0);
}
