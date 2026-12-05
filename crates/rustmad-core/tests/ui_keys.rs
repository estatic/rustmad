//! Клавиатурное управление UI (Задача 5.2): горячие клавиши, строка подсказок, скрипт.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::sync::Arc;

async fn spawn() -> String {
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "nomic-embed-text"),
    );
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ui(std::env::temp_dir(), "terminal".to_string());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn body(url: &str) -> String {
    reqwest::get(url).await.unwrap().text().await.unwrap()
}

/// Значения всех `accesskey="X"` на странице.
fn accesskeys(html: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("accesskey=\"") {
        rest = &rest[i + "accesskey=\"".len()..];
        if let Some(end) = rest.find('"') {
            keys.push(rest[..end].to_string());
            rest = &rest[end..];
        }
    }
    keys
}

#[tokio::test]
async fn page_has_hints_bar_and_keys_script() {
    let app = spawn().await;
    let html = body(&format!("{app}/")).await;

    assert!(
        html.contains("class=\"hints\""),
        "строка подсказок отсутствует: {html}"
    );
    assert!(
        html.contains("/static/keys.js"),
        "скрипт клавиатуры не подключён: {html}"
    );
    // Базовая навигация работает и без JS: подсказки называют клавиши.
    assert!(
        html.contains('/') && html.to_lowercase().contains("f1"),
        "подсказки клавиш неполны"
    );
}

#[tokio::test]
async fn menu_items_have_unique_hotkeys() {
    let app = spawn().await;
    let html = body(&format!("{app}/")).await;

    let keys = accesskeys(&html);
    assert!(
        keys.len() >= 3,
        "ожидались горячие клавиши пунктов: {keys:?}"
    );
    let mut sorted = keys.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), keys.len(), "клавиши не уникальны: {keys:?}");
}

#[tokio::test]
async fn keys_js_is_served() {
    let app = spawn().await;
    let resp = reqwest::get(format!("{app}/static/keys.js")).await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ctype.contains("javascript"), "ctype {ctype}");
    let js = resp.text().await.unwrap();
    assert!(
        js.contains("keydown"),
        "keys.js должен слушать клавиши: {js}"
    );
}
