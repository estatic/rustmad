//! `/c/<id>/events`: события MQTT компонента → SSE (план компонентов, задача 6; спека §8.1).

use rustmad_component::topic_event;
use rustmad_core::components::bus::{handle_publish, Components};
use rustmad_core::components::registry::Registry;
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

const OPS: &str = "ops-secret";
const T: &str = "component-secret-token-0123456789abcdef";

async fn spawn(name: &str) -> (String, Arc<Components>) {
    let d = std::env::temp_dir().join(format!("rustmad-cev-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!(
            "[[component]]\nid = \"maps\"\nbase_url = \"http://127.0.0.1:1\"\ntoken = \"{T}\"\n\
             [[component]]\nid = \"hello\"\nbase_url = \"http://127.0.0.1:2\"\ntoken = \"{T}\"\n"
        ),
    )
    .unwrap();
    let c = Arc::new(Components::new(
        Registry::load(&f, &d.join("components.json")).unwrap(),
    ));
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
        .with_ops_token(Some(OPS.into()))
        .with_components(c.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    (format!("http://{addr}"), c)
}

/// Следующее событие потока: (`event:`, `data:` как JSON). Комментарии keep-alive пропускаются.
async fn next_event(r: &mut reqwest::Response, buf: &mut String) -> (String, Value) {
    loop {
        if let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            let name = block.lines().find_map(|l| l.strip_prefix("event:"));
            let data = block.lines().find_map(|l| l.strip_prefix("data:"));
            if let (Some(n), Some(d)) = (name, data) {
                return (
                    n.trim().to_string(),
                    serde_json::from_str(d.trim()).unwrap(),
                );
            }
            continue;
        }
        let chunk = tokio::time::timeout(Duration::from_secs(5), r.chunk())
            .await
            .expect("событие пришло вовремя")
            .unwrap()
            .expect("поток не закрыт");
        buf.push_str(&String::from_utf8_lossy(&chunk));
    }
}

fn publish(c: &Components, id: &str, name: &str, data: Value) {
    let ev = json!({"ts": "2026-11-26T10:00:00Z", "data": data});
    handle_publish(c, &topic_event(id, name), &serde_json::to_vec(&ev).unwrap());
}

#[tokio::test]
async fn events_for_own_id_only() {
    let (app, c) = spawn("own").await;
    let mut r = reqwest::Client::new()
        .get(format!("{app}/c/maps/events"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let ct = r.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ct.starts_with("text/event-stream"), "{ct}");

    publish(&c, "maps", "state", json!({"done": 1}));
    publish(&c, "hello", "state", json!({"done": 99}));
    publish(&c, "maps", "progress", json!({"done": 2}));

    let mut buf = String::new();
    let (n1, d1) = next_event(&mut r, &mut buf).await;
    assert_eq!((n1.as_str(), &d1["data"]), ("state", &json!({"done": 1})));
    assert_eq!(d1["ts"], "2026-11-26T10:00:00Z");
    let (n2, d2) = next_event(&mut r, &mut buf).await;
    assert_eq!(
        (n2.as_str(), &d2["data"]),
        ("progress", &json!({"done": 2})),
        "событие hello не попало в поток maps"
    );
}

#[tokio::test]
async fn events_need_auth() {
    let (app, _) = spawn("auth").await;
    let http = reqwest::Client::new();
    let r = http
        .get(format!("{app}/c/maps/events"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = http
        .get(format!("{app}/c/maps/events"))
        .bearer_auth("secret")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401, "токен API не открывает события");
    let r = http
        .get(format!("{app}/c/nope/events"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

/// Имя события из темы MQTT с переводом строки не ломает поток (axum `Event::event` паникует).
#[tokio::test]
async fn event_name_with_newline_dropped() {
    let (app, c) = spawn("newline").await;
    let mut r = reqwest::Client::new()
        .get(format!("{app}/c/maps/events"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    publish(&c, "maps", "bad\nname", json!(1));
    publish(&c, "maps", "bad\rname", json!(2));
    publish(&c, "maps", "ok", json!(3));
    let mut buf = String::new();
    let (n, d) = next_event(&mut r, &mut buf).await;
    assert_eq!((n.as_str(), &d["data"]), ("ok", &json!(3)));
}
