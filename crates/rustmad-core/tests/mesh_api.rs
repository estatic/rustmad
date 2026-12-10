//! `/mesh/search` and `/mesh/ask`: the mesh BBS component's own door into the core.

use rustmad_core::chat::ChatClient;
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::http::{router, AppState};
use rustmad_core::mesh::MeshApi;
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

mod common;
use common::fake_zeroclaw::{FakeZeroclaw, Reply};

const MESH: &str = "mesh-token-0123456789abcdef0123456789";
const API: &str = "api-token-0123456789abcdef0123456789ab";

fn point(score: f32, series: &str, title: &str) -> Value {
    json!({"id": 1, "version": 0, "score": score, "payload": {
        "type": "zim", "content_hash": "h", "text": title,
        "sources": [{"series": series, "zim_uuid": "u", "url": "x.html", "title": title}]
    }})
}

struct App {
    url: String,
    _mocks: (MockServer, MockServer),
}

async fn app(zc: &FakeZeroclaw, timeout: Duration) -> App {
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": [{"index": 0, "embedding": [0.5, 0.25]}]})),
        )
        .mount(&embed)
        .await;
    let qdrant = MockServer::start().await;
    let points = vec![
        point(0.9, "file:diary.md", "Diary"),
        point(0.5, "wiki", "Home"),
    ];
    Mock::given(method("POST"))
        .and(path("/collections/library/points/query"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": {"points": points}})),
        )
        .mount(&qdrant)
        .await;
    let cfg = ProviderCfg {
        base_url: embed.uri(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "e").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let search = SearchService::new(QdrantClient::new(&qdrant.uri()), embedder);
    let mesh = MeshApi::new(
        MESH.into(),
        Arc::new(ChatClient::new(&zc.uri, Some("zt".into()), "mesh")),
        Arc::new(ChatClient::new(&zc.uri, Some("zt".into()), "mesh_public")),
        timeout,
    );
    let state = AppState::new(Arc::new(search))
        .with_api_token(Some(API.into()))
        .with_mesh(Arc::new(mesh));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    App {
        url: format!("http://{addr}"),
        _mocks: (embed, qdrant),
    }
}

async fn answer_zc() -> FakeZeroclaw {
    FakeZeroclaw::start(Reply::Answer {
        text: "Short answer — Home".into(),
        model: "m".into(),
    })
    .await
}

async fn ask(app: &App, token: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{}/mesh/ask", app.url))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

async fn get(app: &App, token: &str, p: &str) -> (u16, Value) {
    let r = reqwest::Client::new()
        .get(format!("{}{p}", app.url))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn ask_picks_agent_by_scope_and_prefixes_session() {
    let zc = answer_zc().await;
    let app = app(&zc, Duration::from_secs(5)).await;

    let (s, v) = ask(
        &app,
        MESH,
        json!({"question": "q", "scope": "public", "session": "n1"}),
    )
    .await;
    assert_eq!(
        (s, v["answer"].as_str()),
        (200, Some("Short answer — Home"))
    );
    let (s, _) = ask(
        &app,
        MESH,
        json!({"question": "q", "scope": "all", "session": "n1"}),
    )
    .await;
    assert_eq!(s, 200);

    let seen = zc.seen();
    assert_eq!(seen[0].agent.as_deref(), Some("mesh_public"));
    assert_eq!(seen[1].agent.as_deref(), Some("mesh"));
    assert!(seen[0].session_id.as_deref().unwrap().starts_with("mesh-"));
}

#[tokio::test]
async fn ask_times_out_with_503() {
    let zc = FakeZeroclaw::start(Reply::Hang).await;
    let app = app(&zc, Duration::from_millis(300)).await;
    let (s, v) = ask(
        &app,
        MESH,
        json!({"question": "q", "scope": "all", "session": "n"}),
    )
    .await;
    assert_eq!((s, v["error"].as_str()), (503, Some("llm unavailable")));
}

#[tokio::test]
async fn ask_rejects_bad_scope() {
    let zc = answer_zc().await;
    let app = app(&zc, Duration::from_secs(5)).await;
    let (s, _) = ask(
        &app,
        MESH,
        json!({"question": "q", "scope": "x", "session": "n"}),
    )
    .await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn search_respects_scope() {
    let zc = answer_zc().await;
    let app = app(&zc, Duration::from_secs(5)).await;
    let (s, v) = get(&app, MESH, "/mesh/search?q=x&scope=public").await;
    assert_eq!(s, 200);
    let titles: Vec<&str> = v["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Home"]);
}

#[tokio::test]
async fn mesh_token_opens_only_mesh_routes() {
    let zc = answer_zc().await;
    let app = app(&zc, Duration::from_secs(5)).await;
    assert_eq!(get(&app, MESH, "/search?q=x").await.0, 401);
    assert_eq!(get(&app, MESH, "/services").await.0, 401);
    // The API token does not open the mesh routes either.
    assert_eq!(get(&app, API, "/mesh/search?q=x").await.0, 401);
    assert_eq!(get(&app, "", "/mesh/search?q=x").await.0, 401);
}

#[tokio::test]
async fn mesh_routes_are_absent_without_mesh_config() {
    let state = AppState::new(Arc::new(SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&ProviderCfg::default(), "e"),
    )))
    .with_api_token(Some(API.into()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let r = reqwest::Client::new()
        .get(format!("http://{addr}/mesh/search?q=x"))
        .bearer_auth(MESH)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);
}

#[test]
fn mesh_token_file_needs_32_chars() {
    let dir = std::env::temp_dir().join(format!("rustmad-mesh-token-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("mesh.token");
    let _ = std::fs::remove_file(&p);
    assert_eq!(rustmad_core::mesh::load_token(&p), None);
    std::fs::write(&p, "short\n").unwrap();
    assert_eq!(rustmad_core::mesh::load_token(&p), None);
    std::fs::write(&p, format!("{MESH}\n")).unwrap();
    assert_eq!(rustmad_core::mesh::load_token(&p).as_deref(), Some(MESH));
}

#[test]
fn mesh_config_defaults() {
    let m = rustmad_core::config::MeshCfg::default();
    assert_eq!(m.token_file, None);
    assert_eq!(m.zeroclaw_mesh_agent, "mesh");
    assert_eq!(m.zeroclaw_mesh_public_agent, "mesh_public");
    assert_eq!(m.ask_timeout_secs, 60);
}
