//! Search scope: `public` keeps ZIM and wiki sources, drops uploaded files.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::{is_public_source, Scope, SearchService};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn service(embed_url: &str, qdrant_url: &str) -> SearchService {
    let cfg = ProviderCfg {
        base_url: embed_url.to_string(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    SearchService::new(QdrantClient::new(qdrant_url), embedder)
}

async fn embed_server() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": [{"index": 0, "embedding": [0.5, 0.25]}]})),
        )
        .mount(&s)
        .await;
    s
}

fn point(score: f32, series: &str, title: &str) -> Value {
    json!({"id": 1, "version": 0, "score": score, "payload": {
        "type": "zim", "content_hash": "h", "text": title,
        "sources": [{"series": series, "zim_uuid": "u", "url": format!("{title}.html"), "title": title}]
    }})
}

/// 8 private points first (closest), then 2 public ones.
async fn qdrant_mixed() -> MockServer {
    let mut points: Vec<Value> = (0..8)
        .map(|i| {
            point(
                0.9 - i as f32 * 0.01,
                &format!("file:note{i}.md"),
                &format!("Note{i}"),
            )
        })
        .collect();
    points.push(point(0.5, "wikipedia_ru_all", "Water"));
    points.push(point(0.4, "wiki", "Home"));
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/library/points/query"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"result": {"points": points}})),
        )
        .mount(&s)
        .await;
    s
}

fn sent_limit(reqs: &[wiremock::Request]) -> Value {
    let q = reqs.iter().find(|r| r.method.as_str() == "POST").unwrap();
    serde_json::from_slice::<Value>(&q.body).unwrap()["limit"].clone()
}

#[test]
fn public_sources_are_zim_and_wiki() {
    assert!(is_public_source("wikipedia_ru_all"));
    assert!(is_public_source("uuid:42f7f8df"));
    assert!(is_public_source("wiki"));
    assert!(is_public_source("translation:ru:zim:books/A/X"));
    assert!(is_public_source("translation:en:wiki:slug"));
    assert!(!is_public_source("file:notes.md"));
    assert!(!is_public_source("translation:ru:file:notes.md"));
    assert!(!is_public_source("web:something"));
    assert!(!is_public_source(""));
}

#[test]
fn scope_parses() {
    assert_eq!("all".parse::<Scope>().unwrap(), Scope::All);
    assert_eq!("public".parse::<Scope>().unwrap(), Scope::Public);
    assert!("bad".parse::<Scope>().is_err());
}

#[tokio::test]
async fn public_scope_drops_private_hits_and_oversamples() {
    let (embed, qdrant) = (embed_server().await, qdrant_mixed().await);
    let svc = service(&embed.uri(), &qdrant.uri());

    let hits = svc
        .search_scoped("water", 3, "library", Scope::Public)
        .await
        .unwrap();

    let titles: Vec<&str> = hits.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, ["Water", "Home"]);
    assert_eq!(sent_limit(&qdrant.received_requests().await.unwrap()), 15);
}

#[tokio::test]
async fn public_scope_oversampling_is_capped() {
    let (embed, qdrant) = (embed_server().await, qdrant_mixed().await);
    let svc = service(&embed.uri(), &qdrant.uri());

    svc.search_scoped("water", 20, "library", Scope::Public)
        .await
        .unwrap();

    assert_eq!(sent_limit(&qdrant.received_requests().await.unwrap()), 50);
}

#[tokio::test]
async fn all_scope_is_plain_search() {
    let (embed, qdrant) = (embed_server().await, qdrant_mixed().await);
    let svc = service(&embed.uri(), &qdrant.uri());

    let hits = svc
        .search_scoped("water", 3, "library", Scope::All)
        .await
        .unwrap();

    assert_eq!(hits[0].source, "file:note0.md");
    assert_eq!(sent_limit(&qdrant.received_requests().await.unwrap()), 3);
}

async fn spawn_app(svc: SearchService) -> String {
    let state = AppState::new(Arc::new(svc)).with_lang(rustmad_core::i18n::Lang::Ru);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn http_search_accepts_scope() {
    let (embed, qdrant) = (embed_server().await, qdrant_mixed().await);
    let app = spawn_app(service(&embed.uri(), &qdrant.uri())).await;

    let r = reqwest::get(format!(
        "{app}/search?q=w&top_k=3&collection=library&scope=public"
    ))
    .await
    .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let body: Value = r.json().await.unwrap();
    let sources: Vec<&str> = body["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["source"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["wikipedia_ru_all", "wiki"]);

    let r = reqwest::get(format!("{app}/search?q=w&scope=bad"))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
}
