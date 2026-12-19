//! `GET /ops/jobs` and MCP `ops_jobs`: the background task list.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;

const OPS: &str = "ops-secret";
const AGENT: &str = "agent-secret";

async fn serve() -> String {
    // One directory per call: the tests of this file run in parallel in one process.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rustmad-opsjobs-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let now = rustmad_core::jobs::unix_now();
    std::fs::write(
        dir.join("migrate.progress.json"),
        json!({"collection":"library","done":30,"total":120,"eta_secs":90,"updated":now,"finished":false}).to_string(),
    )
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
        .with_ops_token(Some(OPS.into()))
        .with_agent_ops_token(Some(AGENT.into()))
        .with_index_dir(dir);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    format!("http://{a}")
}

#[tokio::test]
async fn ops_jobs_needs_ops_access() {
    let u = serve().await;
    let r = reqwest::get(format!("{u}/ops/jobs")).await.unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn ops_jobs_lists_the_migration() {
    let u = serve().await;
    let v: Value = reqwest::Client::new()
        .get(format!("{u}/ops/jobs"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t = &v["jobs"][0];
    assert_eq!(t["kind"], "migrate", "{v}");
    assert_eq!(t["state"], "running");
    assert_eq!(t["percent"], 25.0);
    assert_eq!(t["eta_secs"], 90);
}

#[tokio::test]
async fn mcp_ops_jobs_listed_and_answers() {
    let u = serve().await;
    let call = |method: &str, params: Value| {
        let u = u.clone();
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        async move {
            reqwest::Client::new()
                .post(format!("{u}/mcp/ops"))
                .bearer_auth(AGENT)
                .json(&body)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    let list = call("tools/list", json!({})).await;
    assert!(list.to_string().contains("\"ops_jobs\""), "{list}");
    let r = call("tools/call", json!({"name":"ops_jobs","arguments":{}})).await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("migrate") && text.contains("25"), "{text}");
}
