//! Защита от DNS rebinding: без токена сервер принимает только loopback-`Host`
//! и имена из `allowed_hosts`.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn spawn(state: AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

fn base_state() -> AppState {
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
    AppState::new(Arc::new(search)).with_lang(rustmad_core::i18n::Lang::Ru)
}

/// `GET /search?q=` с заданным `Host`. Пустой `q` даёт 400, если запрос дошёл до обработчика.
async fn get_with_host(app: &str, host: &str, auth: Option<&str>) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .get(format!("{app}/search?q="))
        .header("host", host);
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    (status, resp.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn no_token_rejects_foreign_host() {
    let app = spawn(base_state()).await;
    for host in [
        "evil.example",
        "evil.example:8090",
        "10.10.0.50:8090",
        "localhost.evil.example",
    ] {
        let (status, body) = get_with_host(&app, host, None).await;
        assert_eq!(status, 403, "host {host}");
        assert_eq!(body, json!({"error": "host not allowed"}));
    }
}

#[tokio::test]
async fn no_token_allows_loopback_hosts() {
    let app = spawn(base_state()).await;
    for host in [
        "localhost",
        "localhost:8090",
        "LOCALHOST:1",
        "127.0.0.1",
        "127.0.0.1:8090",
        "[::1]",
        "[::1]:8090",
    ] {
        let (status, _) = get_with_host(&app, host, None).await;
        assert_eq!(status, 400, "host {host} must reach the handler");
    }
}

#[tokio::test]
async fn allowed_hosts_extend_the_loopback_list() {
    let app = spawn(base_state().with_allowed_hosts(vec!["rustmad.home".into()])).await;
    for host in ["rustmad.home", "rustmad.home:8090", "RustMad.Home"] {
        let (status, _) = get_with_host(&app, host, None).await;
        assert_eq!(status, 400, "host {host} must reach the handler");
    }
    let (status, _) = get_with_host(&app, "other.home", None).await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn token_set_skips_host_check() {
    let app = spawn(base_state().with_api_token(Some("t0ken".into()))).await;
    let (status, _) = get_with_host(&app, "evil.example", Some("Bearer t0ken")).await;
    assert_eq!(status, 400, "token is the guard; Host is not checked");
}

#[tokio::test]
async fn no_token_rejects_missing_host() {
    let app = spawn(base_state()).await;
    let addr = app.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /search?q= HTTP/1.0\r\n\r\n")
        .await
        .unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).await.unwrap();
    assert!(buf.starts_with("HTTP/1.0 403"), "response: {buf}");
}
