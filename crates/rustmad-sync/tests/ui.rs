mod common;
use common::{pair_fixed, serve, TOKEN};
use serde_json::{json, Value};

async fn get(base: &str, path: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(format!("{base}{path}"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
}

async fn post(base: &str, path: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{base}{path}"))
        .bearer_auth(TOKEN)
        .json(&body)
        .send()
        .await
        .unwrap()
}

#[test]
fn manifest_is_valid_with_a_sync_menu_item() {
    let m = rustmad_sync::component::manifest("http://10.77.0.12:8098");
    let raw = serde_json::to_vec(&m).unwrap();
    let m = rustmad_component::manifest::parse(&raw).unwrap();
    assert_eq!(m.id, "sync");
    assert_eq!(m.menu[0].label, "Sync");
    assert_eq!(m.ui.unwrap().pages, "/ui");
}

#[tokio::test]
async fn page_has_the_controls() {
    let n = serve("home").await;
    let r = get(&n.base, "/ui/").await;
    assert_eq!(r.status(), 200);
    let html = r.text().await.unwrap();
    for id in [
        "sync-now",
        "sync-forget",
        "sync-allow",
        "sync-check",
        "sync-peer",
        "sync-progress",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")), "{id} missing");
    }
    assert!(html.contains("data-texts="));
}

#[tokio::test]
async fn static_files_are_served() {
    let n = serve("home").await;
    let r = get(&n.base, "/static/sync.js").await;
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .contains("javascript"));
    let js = r.text().await.unwrap();
    assert!(js.contains("/c/sync/api"));
    // Wiki pages live on their own name behind the proxy.
    assert!(js.contains("\"https://wiki.home/\""));
    assert_eq!(get(&n.base, "/static/sync.css").await.status(), 200);
    assert_eq!(get(&n.base, "/static/..%2Fsecret").await.status(), 404);
}

#[tokio::test]
async fn state_has_next_run_and_pages_to_check() {
    let n = serve("home").await;
    pair_fixed(&n);
    std::fs::create_dir_all(&n.state.cfg.data_dir).unwrap();
    std::fs::write(
        n.state.cfg.data_dir.join("wiki-check.json"),
        json!([{"slug": "x", "peer": "laptop", "at": 1}]).to_string(),
    )
    .unwrap();
    let v: Value = get(&n.base, "/api/state").await.json().await.unwrap();
    assert_eq!(v["wiki_check"][0]["slug"], "x");
    assert!(v.get("next_run").is_some());
    let r = post(&n.base, "/api/wiki-check/clear", json!({"slug": "x"})).await;
    assert_eq!(r.status(), 200);
    let v: Value = get(&n.base, "/api/state").await.json().await.unwrap();
    assert_eq!(v["wiki_check"], json!([]));
}

#[tokio::test]
async fn break_pair_forgets_the_peer() {
    let n = serve("home").await;
    pair_fixed(&n);
    let r = post(&n.base, "/api/pair/forget", json!({})).await;
    assert_eq!(r.status(), 200);
    assert!(!n.state.cfg.peer_file.exists());
    let v: Value = get(&n.base, "/api/state").await.json().await.unwrap();
    assert_eq!(v["peer"], Value::Null);
}

#[tokio::test]
async fn page_actions_need_the_token() {
    let n = serve("home").await;
    for p in ["/api/pair/forget", "/api/wiki-check/clear", "/api/run"] {
        let r = reqwest::Client::new()
            .post(format!("{}{p}", n.base))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{p}");
    }
}
