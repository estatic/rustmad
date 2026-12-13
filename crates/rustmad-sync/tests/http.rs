use rustmad_sync::config::Config;
use rustmad_sync::AppState;
use std::sync::Arc;

const TOKEN: &str = "sync-secret-token-0123456789abcdef";

async fn serve() -> (String, tempfile::TempDir) {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::parse("node_name = \"home\"").unwrap();
    cfg.token = TOKEN.into();
    cfg.data_dir = d.path().join("data");
    let state = Arc::new(AppState::new(cfg));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    let app = rustmad_sync::http::router(state);
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{a}"), d)
}

#[tokio::test]
async fn well_known_answers_without_token() {
    let (base, _d) = serve().await;
    let r = reqwest::get(format!("{base}/.well-known/rustmad"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(
        v,
        serde_json::json!({"app": "rustmad", "name": "home", "version": rustmad_sync::VERSION, "sync": rustmad_sync::SYNC_PROTOCOL})
    );
}

#[tokio::test]
async fn api_needs_component_token() {
    let (base, _d) = serve().await;
    let c = reqwest::Client::new();
    let r = c.get(format!("{base}/api/state")).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = c
        .get(format!("{base}/api/state"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["peer"], serde_json::Value::Null);
}

#[tokio::test]
async fn health_is_open() {
    let (base, _d) = serve().await;
    let r = reqwest::get(format!("{base}/health")).await.unwrap();
    assert_eq!(r.status(), 200);
}
