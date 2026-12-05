//! UI rustmad-core: страница поиска, список тем, выбор темы по cookie (Задача 5.1).

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// Временный каталог тем с `terminal` и `amber`.
fn themes_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-themes-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for t in ["terminal", "amber"] {
        std::fs::create_dir_all(d.join(t)).unwrap();
        std::fs::write(
            d.join(t).join("theme.css"),
            format!("/* theme: {t} */\nbody {{ color: {t}; }}\n"),
        )
        .unwrap();
    }
    // Каталог без theme.css не является темой.
    std::fs::create_dir_all(d.join("notatheme")).unwrap();
    d
}

async fn spawn(tag: &str, default_theme: &str) -> String {
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "nomic-embed-text");
    let search = SearchService::new(QdrantClient::new("http://127.0.0.1:1"), embedder);
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ui(themes_dir(tag), default_theme.to_string());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn get_with_cookie(url: &str, cookie: Option<&str>) -> (u16, String, String) {
    let mut req = reqwest::Client::new().get(url);
    if let Some(c) = cookie {
        req = req.header("Cookie", c);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status().as_u16();
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    (status, ctype, resp.text().await.unwrap())
}

#[tokio::test]
async fn ui_search_page_renders() {
    let app = spawn("render", "terminal").await;

    let (status, ctype, body) = get_with_cookie(&format!("{app}/"), None).await;

    assert_eq!(status, 200);
    assert!(ctype.contains("text/html"), "ctype {ctype}");
    assert!(body.contains("name=\"q\""), "search input missing: {body}");
    assert!(
        body.contains("/theme.css"),
        "theme stylesheet link missing: {body}"
    );
}

#[tokio::test]
async fn themes_are_discovered_from_directory() {
    let app = spawn("disc", "terminal").await;

    let (status, _, body) = get_with_cookie(&format!("{app}/themes"), None).await;

    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    let names: Vec<&str> = v["themes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert!(names.contains(&"terminal"), "{names:?}");
    assert!(names.contains(&"amber"), "{names:?}");
    assert!(
        !names.contains(&"notatheme"),
        "dir without theme.css is not a theme: {names:?}"
    );
}

#[tokio::test]
async fn theme_cookie_selects_stylesheet() {
    let app = spawn("cookie", "terminal").await;

    let (status, ctype, body) =
        get_with_cookie(&format!("{app}/theme.css"), Some("theme=amber")).await;

    assert_eq!(status, 200);
    assert!(ctype.contains("text/css"), "ctype {ctype}");
    assert!(body.contains("theme: amber"), "wrong theme served: {body}");
}

#[tokio::test]
async fn unknown_theme_falls_back_to_default() {
    let app = spawn("fallback", "terminal").await;

    let (status, _, body) =
        get_with_cookie(&format!("{app}/theme.css"), Some("theme=doesnotexist")).await;

    assert_eq!(status, 200);
    assert!(
        body.contains("theme: terminal"),
        "must fall back to default: {body}"
    );
}

#[tokio::test]
async fn theme_name_cannot_escape_themes_dir() {
    let app = spawn("traversal", "terminal").await;

    for evil in [
        "theme=../../../../etc/passwd",
        "theme=..%2f..%2fetc",
        "theme=/etc/passwd",
    ] {
        let (status, _, body) = get_with_cookie(&format!("{app}/theme.css"), Some(evil)).await;
        assert_eq!(status, 200, "cookie {evil}");
        assert!(
            body.contains("theme: terminal"),
            "traversal {evil} must fall back to default, got: {body}"
        );
        assert!(!body.contains("root:"), "leaked /etc/passwd for {evil}");
    }
}
