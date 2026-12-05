//! UI публичен по умолчанию: оболочка UI доступна без токена; API остаётся под токеном.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::path::PathBuf;
use std::sync::Arc;

fn themes_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-pub-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("terminal")).unwrap();
    std::fs::write(d.join("terminal").join("theme.css"), "body{}").unwrap();
    d
}

async fn spawn(tag: &str, token: Option<&str>) -> String {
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
        .with_ui(themes_dir(tag), "terminal".to_string())
        .with_api_token(token.map(str::to_string));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn code(url: &str, host: Option<&str>) -> u16 {
    let mut req = reqwest::Client::new().get(url);
    if let Some(h) = host {
        req = req.header("host", h);
    }
    req.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn ui_shell_is_public_even_when_token_set() {
    // Токен задан, но оболочка UI открывается без Authorization.
    let app = spawn("shell", Some("secret")).await;
    for path in ["/", "/themes", "/theme.css", "/static/keys.js"] {
        assert_eq!(code(&format!("{app}{path}"), None).await, 200, "{path}");
    }
}

#[tokio::test]
async fn library_and_wiki_reads_are_public() {
    // Чтение библиотеки и вики — публично (даже с токеном). Не 401/403.
    let app = spawn("read", Some("secret")).await;
    for path in ["/library", "/wiki/"] {
        let c = code(&format!("{app}{path}"), None).await;
        assert!(
            c != 401 && c != 403,
            "{path} должен быть публичным, got {c}"
        );
    }
}

#[tokio::test]
async fn wiki_write_stays_protected() {
    // Запись в вики (не-GET) остаётся под токеном.
    let app = spawn("write", Some("secret")).await;
    let c = reqwest::Client::new()
        .put(format!("{app}/wiki/Page"))
        .body("x")
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    assert_eq!(c, 401, "запись в вики без токена должна быть 401");
}

#[tokio::test]
async fn api_stays_protected_when_ui_public() {
    // При публичном UI API остаётся под токеном.
    let app = spawn("api", Some("secret")).await;
    assert_eq!(
        code(&format!("{app}/search?q=x"), None).await,
        401,
        "/search"
    );
    assert_eq!(
        code(&format!("{app}/services"), None).await,
        401,
        "/services"
    );
}

#[tokio::test]
async fn public_ui_is_host_guarded() {
    // Без токена оболочка UI всё равно защищена от DNS rebinding (чужой Host → 403).
    let app = spawn("host", None).await;
    assert_eq!(
        code(&format!("{app}/"), Some("evil.example")).await,
        403,
        "foreign host"
    );
    assert_eq!(
        code(&format!("{app}/"), Some("localhost")).await,
        200,
        "loopback host"
    );
}
