//! Жалоба 2026-11-18: при обновлении прогресса перерисовывается вся таблица. Сервер сам
//! шлёт снимок файлов и прогресса (Server-Sent Events) — и только когда он изменился.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::files::FileStore;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

const OPS: &str = "ops-secret";

async fn spawn() -> (String, Arc<FileStore>) {
    // One path per call: the tests of this file run in parallel in one process.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rustmad-events-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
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
    let store = Arc::new(FileStore::new(dir.join("library"), dir.join("files.json")));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_ops_token(Some(OPS.into()))
        .with_files(store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    (format!("http://{addr}"), store)
}

/// Следующее событие `data:` потока (JSON).
async fn next_event(r: &mut reqwest::Response, buf: &mut String) -> Value {
    loop {
        if let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            if let Some(data) = block.lines().find_map(|l| l.strip_prefix("data:")) {
                return serde_json::from_str(data.trim()).unwrap();
            }
            continue;
        }
        let chunk = tokio::time::timeout(Duration::from_secs(10), r.chunk())
            .await
            .expect("событие пришло вовремя")
            .unwrap()
            .expect("поток не закрыт");
        buf.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn files_events_push_snapshot_and_changes() {
    let (app, store) = spawn().await;
    let mut r = reqwest::Client::new()
        .get(format!("{app}/ops/files/events"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let ct = r.headers()["content-type"].to_str().unwrap().to_string();
    assert!(ct.starts_with("text/event-stream"), "{ct}");
    let mut buf = String::new();
    let first = next_event(&mut r, &mut buf).await;
    assert_eq!(first["files"].as_array().unwrap().len(), 0, "{first}");
    assert!(first["jobs"].is_object(), "{first}");

    store
        .receive("a.md", axum::body::Body::from("# A\n\nx"))
        .await
        .unwrap();
    let next = next_event(&mut r, &mut buf).await;
    assert_eq!(
        next["files"][0]["name"], "a.md",
        "изменение пришло само: {next}"
    );
}

#[tokio::test]
async fn files_events_need_auth() {
    let (app, _) = spawn().await;
    let r = reqwest::get(format!("{app}/ops/files/events"))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
}
