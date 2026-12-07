//! Maps 3c: `POST /chat` with `agent: "navigator"` — the ZeroClaw agent `navigator`.
//! Sessions `nav-…` (set by the server), no web search, no library sources.

use rustmad_core::chat::ChatClient;
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;

mod common;
use common::fake_zeroclaw::{FakeZeroclaw, Reply};

fn base_state() -> AppState {
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
}

async fn spawn(state: AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn chat(app: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{app}/chat"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

async fn fake(text: &str) -> FakeZeroclaw {
    FakeZeroclaw::start(Reply::Answer {
        text: text.into(),
        model: "m1".into(),
    })
    .await
}

/// Both agents on one fake ZeroClaw; the agent name tells them apart.
async fn app_with_both(zc: &FakeZeroclaw) -> String {
    let a = ChatClient::new(&zc.uri, Some("zt".into()), "assistant");
    let n = ChatClient::new(&zc.uri, Some("zt".into()), "navigator");
    spawn(
        base_state()
            .with_chat(Arc::new(a))
            .with_nav_chat(Arc::new(n)),
    )
    .await
}

#[tokio::test]
async fn navigator_request_reaches_navigator_agent() {
    let zc = fake("56 км, около 45 мин.").await;
    let app = app_with_both(&zc).await;
    let (s, body) = chat(
        &app,
        json!({"message": "маршрут Загреб — Карловац", "session": "s1", "agent": "navigator"}),
    )
    .await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["answer"], "56 км, около 45 мин.");
    assert_eq!(body["sources"], json!([]), "no library sources: {body}");
    assert!(body.get("web").is_none(), "{body}");
    let seen = zc.seen();
    assert_eq!(seen[0].agent.as_deref(), Some("navigator"));
    assert_eq!(seen[0].session_id.as_deref(), Some("nav-s1"));
}

#[tokio::test]
async fn assistant_is_the_default_and_unchanged() {
    let zc = fake("ok").await;
    let app = app_with_both(&zc).await;
    for body in [
        json!({"message": "привет", "session": "s1"}),
        json!({"message": "привет", "session": "s1", "agent": "assistant"}),
    ] {
        let (s, b) = chat(&app, body).await;
        assert_eq!(s, 200, "{b}");
    }
    let seen = zc.seen();
    assert!(seen.iter().all(|r| r.agent.as_deref() == Some("assistant")));
    assert!(seen.iter().all(|r| r.session_id.as_deref() == Some("s1")));
}

#[tokio::test]
async fn unknown_agent_and_nav_session_are_refused() {
    let zc = fake("ok").await;
    let app = app_with_both(&zc).await;
    let (s, _) = chat(&app, json!({"message": "x", "agent": "operator"})).await;
    assert_eq!(s, 400);
    let (s, _) = chat(&app, json!({"message": "x", "session": "nav-s1"})).await;
    assert_eq!(s, 400);
    let (s, _) = chat(
        &app,
        json!({"message": "x", "session": "nav-s1", "agent": "navigator"}),
    )
    .await;
    assert_eq!(s, 400);
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn navigator_not_configured_is_503() {
    let zc = fake("ok").await;
    let a = ChatClient::new(&zc.uri, Some("zt".into()), "assistant");
    let app = spawn(base_state().with_chat(Arc::new(a))).await;
    let (s, _) = chat(&app, json!({"message": "x", "agent": "navigator"})).await;
    assert_eq!(s, 503);
}
