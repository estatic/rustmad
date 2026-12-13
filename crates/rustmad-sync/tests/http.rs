mod common;
use common::{serve, TOKEN};

#[tokio::test]
async fn well_known_answers_without_token() {
    let n = serve("home").await;
    let base = n.base.clone();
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
    let n = serve("home").await;
    let base = n.base.clone();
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
    let n = serve("home").await;
    let base = n.base.clone();
    let r = reqwest::get(format!("{base}/health")).await.unwrap();
    assert_eq!(r.status(), 200);
}
