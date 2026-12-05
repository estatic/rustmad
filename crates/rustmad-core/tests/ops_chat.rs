//! Задача C.3: `POST /ops/chat` — чат с агентом операций ZeroClaw (`operator`).
//! Только по токену операций: агент имеет инструменты записи (`/mcp/ops`).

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

const TOKEN: &str = "secret";
const OPS: &str = "ops-secret";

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
        .with_api_token(Some(TOKEN.into()))
        .with_ops_token(Some(OPS.into()))
}

async fn spawn(state: AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn post(app: &str, body: Value, token: Option<&str>) -> (u16, Value) {
    let mut r = reqwest::Client::new()
        .post(format!("{app}/ops/chat"))
        .json(&body);
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.send().await.unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

async fn mock_operator() -> FakeZeroclaw {
    FakeZeroclaw::start(Reply::Answer {
        text: "Все службы работают.".into(),
        model: "m1".into(),
    })
    .await
}

#[tokio::test]
async fn ops_chat_proxies_to_operator_agent() {
    let zc = mock_operator().await;
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "operator");
    let app = spawn(base_state().with_ops_chat(Arc::new(client))).await;

    let (s, body) = post(&app, json!({"message": "статус служб"}), Some(OPS)).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["answer"], "Все службы работают.");
    assert_eq!(body["model"], "m1");
    let seen = zc.seen();
    assert_eq!(seen[0].agent.as_deref(), Some("operator"));
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer zt"));
}

#[tokio::test]
async fn ops_chat_refuses_api_token_and_anonymous() {
    let zc = mock_operator().await;
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "operator");
    let app = spawn(base_state().with_ops_chat(Arc::new(client))).await;

    let msg = json!({"message": "статус служб"});
    assert_eq!(post(&app, msg.clone(), None).await.0, 401);
    assert_eq!(post(&app, msg, Some(TOKEN)).await.0, 401);
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn ops_chat_unconfigured_is_503() {
    let app = spawn(base_state()).await;
    let (s, _) = post(&app, json!({"message": "статус"}), Some(OPS)).await;
    assert_eq!(s, 503);
}

#[tokio::test]
async fn ops_chat_validates_message() {
    let zc = mock_operator().await;
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "operator");
    let app = spawn(base_state().with_ops_chat(Arc::new(client))).await;
    assert_eq!(post(&app, json!({"message": ""}), Some(OPS)).await.0, 400);
    assert_eq!(post(&app, json!({}), Some(OPS)).await.0, 400);
}

/// Сессии агента операций — в своём пространстве имён: сервер ставит префикс `ops-`.
/// Контекст беседы сохраняется внутри сессии.
#[tokio::test]
async fn ops_chat_session_is_namespaced_and_keeps_context() {
    let zc = FakeZeroclaw::start(Reply::Recall).await;
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "operator");
    let app = spawn(base_state().with_ops_chat(Arc::new(client))).await;
    post(
        &app,
        json!({"message": "переиндексируй ru", "session": "abc"}),
        Some(OPS),
    )
    .await;
    let (s, body) = post(
        &app,
        json!({"message": "статус?", "session": "abc"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 200, "{body}");
    assert!(
        body["answer"]
            .as_str()
            .unwrap()
            .ends_with("переиндексируй ru"),
        "{body}"
    );
    assert_eq!(zc.seen()[0].session_id.as_deref(), Some("ops-abc"));
}

/// Публичный чат не может взять сессию агента операций.
#[tokio::test]
async fn public_chat_rejects_ops_session() {
    let zc = mock_operator().await;
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "assistant");
    let app = spawn(base_state().with_chat(Arc::new(client))).await;
    let r = reqwest::Client::new()
        .post(format!("{app}/chat"))
        .json(&json!({"message": "привет", "session": "ops-abc"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    assert!(zc.seen().is_empty());
}
