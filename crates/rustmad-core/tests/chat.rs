//! `POST /chat` — прокси к шлюзу ZeroClaw `GET /ws/chat` (WebSocket).
//! Webhook ZeroClaw не хранит беседу; `/ws/chat` хранит её по `session_id`.

mod common;

use common::fake_zeroclaw::{FakeZeroclaw, Reply};
use rustmad_core::chat::ChatClient;
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn base_state() -> AppState {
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
    // Токен rustmad задан: чат обязан работать без него (публичный).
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

fn answer(text: &str, model: &str) -> Reply {
    Reply::Answer {
        text: text.into(),
        model: model.into(),
    }
}

async fn spawn_with_zeroclaw(zc: &FakeZeroclaw) -> String {
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "assistant");
    spawn(base_state().with_chat(Arc::new(client))).await
}

async fn post_chat(app: &str, body: Value) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{app}/chat"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    (status, r.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn chat_proxies_to_zeroclaw_ws_without_rustmad_token() {
    let zc = FakeZeroclaw::start(answer("Ток — это…", "m1")).await;
    let app = spawn_with_zeroclaw(&zc).await;

    let (status, body) =
        post_chat(&app, json!({"message": "что такое ток", "session": "s-1"})).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(body["answer"], "Ток — это…");
    assert_eq!(body["model"], "m1");
    // Поиск недоступен — источников нет, но ответ ассистента приходит.
    assert_eq!(body["sources"], json!([]), "{body}");
    let seen = zc.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].agent.as_deref(), Some("assistant"));
    assert_eq!(seen[0].session_id.as_deref(), Some("s-1"));
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer zt"));
    assert!(
        seen[0]
            .protocol
            .as_deref()
            .unwrap_or_default()
            .contains("zeroclaw.v1"),
        "{:?}",
        seen[0].protocol
    );
    assert_eq!(seen[0].frames[0]["type"], "connect");
    let msgs: Vec<&Value> = seen[0]
        .frames
        .iter()
        .filter(|f| f["type"] == "message")
        .collect();
    assert_eq!(msgs.len(), 1);
    assert_eq!(
        msgs[0]["content"],
        "[reply language: Russian]\nчто такое ток"
    );
}

#[tokio::test]
async fn chat_tells_assistant_the_app_language() {
    let zc = FakeZeroclaw::start(answer("Current is…", "m1")).await;
    let client = ChatClient::new(&zc.uri, Some("zt".into()), "assistant");
    let app = spawn(
        base_state()
            .with_chat(Arc::new(client))
            .with_lang(rustmad_core::i18n::Lang::En),
    )
    .await;
    let (status, _) = post_chat(
        &app,
        json!({"message": "what is current", "session": "s-2"}),
    )
    .await;
    assert_eq!(status, 200);
    let seen = zc.seen();
    let msg = seen[0]
        .frames
        .iter()
        .find(|f| f["type"] == "message")
        .unwrap();
    assert_eq!(msg["content"], "[reply language: English]\nwhat is current");
}

/// Главное: ZeroClaw помнит прошлые реплики своей сессии, и только её.
#[tokio::test]
async fn chat_keeps_context_within_session() {
    let zc = FakeZeroclaw::start(Reply::Recall).await;
    let app = spawn_with_zeroclaw(&zc).await;

    post_chat(&app, json!({"message": "слово БИРЮЗА", "session": "s-1"})).await;
    let (s, b) = post_chat(&app, json!({"message": "какое слово?", "session": "s-1"})).await;
    assert_eq!(s, 200, "{b}");
    assert!(
        b["answer"].as_str().unwrap().ends_with("слово БИРЮЗА"),
        "{b}"
    );

    let (_, other) = post_chat(&app, json!({"message": "какое слово?", "session": "s-2"})).await;
    assert_eq!(other["answer"], "", "{other}");
}

/// Без сессии каждый вопрос — новая беседа: свой id, чужая история не видна.
#[tokio::test]
async fn chat_without_session_starts_fresh_each_time() {
    let zc = FakeZeroclaw::start(Reply::Recall).await;
    let app = spawn_with_zeroclaw(&zc).await;

    post_chat(&app, json!({"message": "раз"})).await;
    let (s, b) = post_chat(&app, json!({"message": "два"})).await;

    assert_eq!(s, 200, "{b}");
    assert_eq!(b["answer"], "", "{b}");
    let seen = zc.seen();
    let (a, c) = (seen[0].session_id.clone(), seen[1].session_id.clone());
    assert!(a.is_some() && c.is_some(), "{seen:?}");
    assert_ne!(a, c);
}

#[tokio::test]
async fn chat_not_configured_is_503() {
    let app = spawn(base_state()).await;
    let (status, body) = post_chat(&app, json!({"message": "привет"})).await;
    assert_eq!(status, 503, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("not configured"),
        "{body}"
    );
}

#[tokio::test]
async fn chat_rejects_bad_input_without_calling_zeroclaw() {
    let zc = FakeZeroclaw::start(answer("a", "m")).await;
    let app = spawn_with_zeroclaw(&zc).await;

    let long = "я".repeat(4001);
    for body in [
        json!({"message": long}),
        json!({"message": "   "}),
        json!({"message": "ok", "session": "bad session!"}),
        json!({"message": "ok", "session": "x".repeat(129)}),
        json!({"text": "no message"}),
    ] {
        let (status, resp) = post_chat(&app, body.clone()).await;
        assert_eq!(status, 400, "{body} → {resp}");
        assert!(resp["error"].is_string(), "{resp}");
    }
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn chat_accepts_exactly_4000_chars() {
    let zc = FakeZeroclaw::start(answer("a", "m")).await;
    let app = spawn_with_zeroclaw(&zc).await;
    let (status, _) = post_chat(&app, json!({"message": "я".repeat(4000)})).await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn chat_passes_429_with_retry_after() {
    let zc =
        FakeZeroclaw::start(Reply::Http(429, json!({"error": "rate", "retry_after": 7}))).await;
    let app = spawn_with_zeroclaw(&zc).await;
    let (s, b) = post_chat(&app, json!({"message": "a"})).await;
    assert_eq!(s, 429, "{b}");
}

/// Отказ шлюза, кадр `error`, обрыв без `done`, запрос подтверждения — 502, без зависания.
#[tokio::test]
async fn chat_maps_gateway_failures_to_502() {
    for reply in [
        Reply::Http(500, json!({"error": "LLM request failed"})),
        Reply::Http(401, json!({"error": "unauthorized"})),
        Reply::Error("LLM request failed".into()),
        Reply::Close,
        Reply::Approval,
    ] {
        let zc = FakeZeroclaw::start(reply).await;
        let app = spawn_with_zeroclaw(&zc).await;
        let (s, b) = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            post_chat(&app, json!({"message": "a"})),
        )
        .await
        .expect("chat must not hang");
        assert_eq!(s, 502, "{b}");
        assert!(b["error"].as_str().unwrap().contains("unavailable"), "{b}");
    }
}

#[tokio::test]
async fn chat_unreachable_zeroclaw_is_502() {
    let client = ChatClient::new("http://127.0.0.1:1", None, "assistant");
    let app = spawn(base_state().with_chat(Arc::new(client))).await;
    let (status, _) = post_chat(&app, json!({"message": "a"})).await;
    assert_eq!(status, 502);
}

#[tokio::test]
async fn chat_cross_origin_post_is_403() {
    let zc = FakeZeroclaw::start(answer("a", "m")).await;
    let app = spawn_with_zeroclaw(&zc).await;
    let r = reqwest::Client::new()
        .post(format!("{app}/chat"))
        .header("origin", "http://evil.example")
        .json(&json!({"message": "a"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);
    assert!(zc.seen().is_empty());
}

/// Источники ответа ищет сам rustmad (параллельно с ZeroClaw): ссылки есть,
/// даже если модель не вызвала инструмент поиска.
#[tokio::test]
async fn chat_returns_sources_from_own_search_with_reader_links() {
    use rustmad_core::embed::RetryPolicy;
    use rustmad_core::library::LibraryService;
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": [{"index": 0, "embedding": [0.5, 0.25]}]})),
        )
        .mount(&embed)
        .await;
    let qdrant = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/collections/library/points/query"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {"points": [
            {"id": 1, "version": 0, "score": 0.84, "payload": {"type": "zim", "content_hash": "h", "text": "Реактор — устройство.",
             "sources": [{"series": "kiwix.wikibooks_be_all", "zim_uuid": "u", "url": "Ядерный_реактор", "title": "Ядерный реактор"}]}},
            {"id": 2, "version": 0, "score": 0.81, "payload": {"type": "zim", "content_hash": "h2", "text": "Второй фрагмент той же статьи.",
             "sources": [{"series": "kiwix.wikibooks_be_all", "zim_uuid": "u", "url": "Ядерный_реактор", "title": "Ядерный реактор"}]}}
        ]}})))
        .mount(&qdrant)
        .await;
    let kiwix = MockServer::start().await;
    let xml = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kiwix_entries.xml"),
    )
    .unwrap();
    Mock::given(method("GET"))
        .and(path("/catalog/v2/entries"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(xml, "application/atom+xml"))
        .mount(&kiwix)
        .await;
    let zc = FakeZeroclaw::start(answer("Без ссылок.", "m")).await;

    let cfg = ProviderCfg {
        base_url: embed.uri(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "nomic-embed-text").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: std::time::Duration::from_millis(1),
    });
    let search = SearchService::new(QdrantClient::new(&qdrant.uri()), embedder);
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_library(Arc::new(LibraryService::new(&kiwix.uri())))
        .with_chat(Arc::new(ChatClient::new(&zc.uri, None, "assistant")));
    let app = spawn(state).await;

    let (status, body) = post_chat(&app, json!({"message": "ядерный реактор"})).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(body["answer"], "Без ссылок.");
    let src = &body["sources"][0];
    assert_eq!(src["title"], "Ядерный реактор", "{body}");
    assert_eq!(
        src["reader"],
        "/reader?book=wikibooks_be_all_nopic_2017-02&path=%D0%AF%D0%B4%D0%B5%D1%80%D0%BD%D1%8B%D0%B9_%D1%80%D0%B5%D0%B0%D0%BA%D1%82%D0%BE%D1%80",
        "{body}"
    );
    assert!(src["score"].as_f64().unwrap() > 0.8, "{body}");
    // Фрагменты одной статьи — один источник.
    assert_eq!(body["sources"].as_array().unwrap().len(), 1, "{body}");
}
