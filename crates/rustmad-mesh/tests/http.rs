//! HTTP of the mesh component: token, settings, status, journal, page, manifest.

use rustmad_mesh::config::Config;
use rustmad_mesh::journal::{Entry, Journal, Outcome};
use rustmad_mesh::settings::{NodeId, Settings, Store};
use rustmad_mesh::transport::{KnownNode, LinkStatus, NodeInfo};
use rustmad_mesh::AppState;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::watch;

const TOKEN: &str = "component-token-0123456789abcdef0123";

const CFG: &str = r#"
token = "component-token-0123456789abcdef0123"
[core]
url = "http://core.example:8090"
token = "mesh-core-token-0123456789abcdef0123"
[node]
transport = "http"
http_url = "http://meshtastic.local"
"#;

struct App {
    url: String,
    settings: Arc<Store>,
    _dir: tempfile::TempDir,
}

async fn app() -> App {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Arc::new(Config::parse(CFG).unwrap());
    let settings = Arc::new(Store::open(dir.path()));
    let journal = Arc::new(Journal::open(dir.path(), 30).unwrap());
    journal.append(&Entry {
        ts: 1,
        from: NodeId(2),
        allowed: true,
        command: "что такое ток".into(),
        outcome: Outcome::Llm,
        packets: 2,
        ms: 900,
    });
    let info = NodeInfo {
        num: NodeId(0x0a0b0c0d),
        long_name: "Home base".into(),
        short_name: "HOME".into(),
        firmware: "2.7.15".into(),
        nodes: vec![KnownNode {
            num: NodeId(2),
            long_name: "Pocket".into(),
            short_name: "P".into(),
        }],
    };
    let (tx, link) = watch::channel(LinkStatus::Up(info));
    std::mem::forget(tx);
    let state = Arc::new(AppState {
        cfg,
        settings: settings.clone(),
        journal,
        link,
        presence: None,
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(l, rustmad_mesh::http::router(state))
            .await
            .unwrap()
    });
    App {
        url: format!("http://{addr}"),
        settings,
        _dir: dir,
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn get(a: &App, path: &str, token: &str) -> (u16, String) {
    let r = client()
        .get(format!("{}{path}", a.url))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

#[tokio::test]
async fn everything_but_health_needs_the_token() {
    let a = app().await;
    assert_eq!(get(&a, "/health", "").await.0, 200);
    for p in ["/api/settings", "/api/status", "/api/journal", "/ui/"] {
        assert_eq!(get(&a, p, "wrong").await.0, 401, "{p}");
        assert_eq!(get(&a, p, TOKEN).await.0, 200, "{p}");
    }
}

#[tokio::test]
async fn settings_round_trip_and_validation() {
    let a = app().await;
    let put = |body: Value| {
        client()
            .put(format!("{}/api/settings", a.url))
            .bearer_auth(TOKEN)
            .json(&body)
            .send()
    };
    let mut s = serde_json::to_value(Settings::default()).unwrap();
    s["packet_bytes"] = json!(300);
    assert_eq!(put(s.clone()).await.unwrap().status().as_u16(), 400);
    s["packet_bytes"] = json!(180);
    s["max_packets"] = json!(0);
    assert_eq!(put(s.clone()).await.unwrap().status().as_u16(), 400);
    s["max_packets"] = json!(4);
    s["enabled"] = json!(true);
    s["mode"] = json!("open");
    s["allow"] = json!(["!00000002"]);
    assert_eq!(put(s.clone()).await.unwrap().status().as_u16(), 200);
    // The running BBS reads the store: no restart needed.
    let now = a.settings.get();
    assert!(now.enabled);
    assert_eq!(
        (now.packet_bytes, now.max_packets, now.allow.clone()),
        (180, 4, vec![NodeId(2)])
    );
    let (_, body) = get(&a, "/api/settings", TOKEN).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["mode"],
        "open"
    );
    s["allow"] = json!(["bad"]);
    assert_eq!(put(s).await.unwrap().status().as_u16(), 400);
}

#[tokio::test]
async fn status_shows_the_node_and_its_peers() {
    let a = app().await;
    let (_, body) = get(&a, "/api/status", TOKEN).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["link"], "up");
    assert_eq!(v["node"]["num"], "!0a0b0c0d");
    assert_eq!(v["node"]["long_name"], "Home base");
    assert_eq!(v["nodes"][0]["num"], "!00000002");
    assert_eq!(v["enabled"], false);
}

#[tokio::test]
async fn journal_lists_entries() {
    let a = app().await;
    let (_, body) = get(&a, "/api/journal?n=10", TOKEN).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v[0]["outcome"], "llm");
    assert_eq!(v[0]["from"], "!00000002");
}

#[tokio::test]
async fn page_has_the_http_client_warning() {
    let a = app().await;
    let (s, body) = get(&a, "/ui/", TOKEN).await;
    assert_eq!(s, 200);
    assert!(body.contains("/c/mesh/static/mesh.js"));
    assert!(body.contains("HTTP API"), "{body}");
}

#[test]
fn manifest_passes_the_contract_check() {
    let m = rustmad_mesh::manifest::manifest("http://mesh.example:8098");
    let raw = serde_json::to_vec(&m).unwrap();
    let parsed = rustmad_component::manifest::parse(&raw).unwrap();
    assert_eq!(parsed.id, "mesh");
    assert_eq!(parsed.menu[0].key, Some('b'));
}

#[tokio::test]
async fn long_node_list_does_not_hide_save() {
    let a = app().await;
    let (_, css) = get(&a, "/static/mesh.css", TOKEN).await;
    assert!(
        css.contains(".mesh-save") && css.contains("position: sticky"),
        "Save stays in view"
    );
    assert!(
        css.contains(".known") && css.contains("overflow-y: auto"),
        "the list scrolls in its own box"
    );
    let (_, js) = get(&a, "/static/mesh.js", TOKEN).await;
    assert!(
        js.contains("mesh-known-filter"),
        "a filter for the known nodes"
    );
    let (_, page) = get(&a, "/ui/", TOKEN).await;
    assert!(page.contains("filter"), "filter text for the script");
}
