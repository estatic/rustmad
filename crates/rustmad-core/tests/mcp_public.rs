//! `/mcp/public`: library tools limited to public sources (mesh BBS for strangers).

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn point(score: f32, series: &str, title: &str) -> Value {
    json!({"id": 1, "version": 0, "score": score, "payload": {
        "type": "zim", "content_hash": "h", "text": format!("{title} text"),
        "sources": [{"series": series, "zim_uuid": "u", "url": format!("{title}.html"), "title": title}]
    }})
}

async fn app() -> String {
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
        point(0.5, "wikipedia_ru_all", "Water"),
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
    let embedder = Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let search = SearchService::new(QdrantClient::new(&qdrant.uri()), embedder);
    let state = AppState::new(Arc::new(search));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    // Keep the mock servers alive for the whole test.
    std::mem::forget(embed);
    std::mem::forget(qdrant);
    format!("http://{addr}")
}

async fn rpc(url: &str, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let r = reqwest::Client::new()
        .post(url)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    r.json().await.unwrap()
}

async fn search_text(url: &str, args: Value) -> String {
    let v = rpc(
        url,
        "tools/call",
        json!({"name": "library_search", "arguments": args}),
    )
    .await;
    v["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn public_tools_are_library_read_only() {
    let app = app().await;
    let v = rpc(&format!("{app}/mcp/public"), "tools/list", json!({})).await;
    let mut names: Vec<&str> = v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["library_get", "library_list", "library_search"]);
}

#[tokio::test]
async fn public_search_never_returns_private_sources() {
    let app = app().await;
    let url = format!("{app}/mcp/public");
    let text = search_text(&url, json!({"query": "water"})).await;
    assert!(text.contains("Water"), "{text}");
    assert!(!text.contains("Diary") && !text.contains("file:"), "{text}");
    // The agent cannot widen the scope through arguments.
    let text = search_text(&url, json!({"query": "diary", "scope": "all"})).await;
    assert!(!text.contains("Diary"), "{text}");
}

#[tokio::test]
async fn public_endpoint_hides_other_tools() {
    let app = app().await;
    let v = rpc(
        &format!("{app}/mcp/public"),
        "tools/call",
        json!({"name": "library_ingest", "arguments": {"path": "x", "collection": "c"}}),
    )
    .await;
    assert_eq!(v["result"]["isError"], true);
}

#[tokio::test]
async fn plain_mcp_still_finds_private_sources() {
    let app = app().await;
    let text = search_text(&format!("{app}/mcp"), json!({"query": "diary"})).await;
    assert!(text.contains("Diary"), "{text}");
}
