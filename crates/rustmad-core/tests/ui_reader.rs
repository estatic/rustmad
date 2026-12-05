//! Задача B.2: модальная читалка — контейнер модалки, `reader.js`, его раздача.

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
    // Токен задан: скрипт читалки обязан быть публичным.
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ui(std::env::temp_dir(), "terminal".to_string())
        .with_api_token(Some("secret".into()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn page_has_modal_container_and_reader_script() {
    let app = spawn().await;
    let html = reqwest::get(format!("{app}/"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(html.contains("id=\"reader-modal\""), "{html}");
    assert!(html.contains("role=\"dialog\""), "{html}");
    assert!(html.contains("aria-modal=\"true\""), "{html}");
    // Модалка скрыта, пока читалка не открыта.
    let modal = &html[html.find("id=\"reader-modal\"").unwrap()..];
    let tag_end = modal.find('>').unwrap();
    assert!(modal[..tag_end].contains("hidden"), "{html}");
    assert!(html.contains("class=\"modal-close\""), "{html}");
    assert!(html.contains("/static/reader.js"), "{html}");
}

#[tokio::test]
async fn reader_js_is_served_publicly() {
    let app = spawn().await;
    let resp = reqwest::get(format!("{app}/static/reader.js"))
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let ctype = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(ctype.contains("javascript"), "ctype {ctype}");
    let js = resp.text().await.unwrap();
    for needle in ["data-reader", "fetch(", "Escape", "Tab", "reader-modal"] {
        assert!(js.contains(needle), "reader.js lacks {needle:?}");
    }
}
