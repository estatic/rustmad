//! Answers from the core: the LLM first, search when the LLM is down.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rustmad_mesh::answer::{Answer, Answerer, Scope};
use rustmad_mesh::core_client::CoreClient;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const TOKEN: &str = "mesh-core-token-0123456789abcdef0123";

#[derive(Clone)]
struct Fake {
    ask: (u16, Value),
    hits: Value,
    seen: Arc<Mutex<Vec<(String, String)>>>, // (route, scope)
}

async fn ask(
    State(f): State<Fake>,
    h: HeaderMap,
    Json(b): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(h["authorization"], format!("Bearer {TOKEN}").as_str());
    f.seen
        .lock()
        .unwrap()
        .push(("ask".into(), b["scope"].as_str().unwrap().into()));
    (
        StatusCode::from_u16(f.ask.0).unwrap(),
        Json(f.ask.1.clone()),
    )
}

async fn search(State(f): State<Fake>, Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    f.seen
        .lock()
        .unwrap()
        .push(("search".into(), q["scope"].clone()));
    Json(json!({"hits": f.hits.clone()}))
}

async fn core(ask_reply: (u16, Value), hits: Value) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let f = Fake {
        ask: ask_reply,
        hits,
        seen: seen.clone(),
    };
    let app = Router::new()
        .route("/mesh/ask", post(ask))
        .route("/mesh/search", get(search))
        .with_state(f);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

fn hit(title: &str, snippet: &str) -> Value {
    json!({"score": 0.9, "title": title, "source": "wiki", "url": "x", "snippet": snippet})
}

#[tokio::test]
async fn llm_answer_is_cut_to_350_bytes() {
    let long = "слово ".repeat(100);
    let (url, seen) = core((200, json!({"answer": long})), json!([])).await;
    let a = Answerer::new(CoreClient::new(&url, TOKEN));
    match a.answer("q", Scope::Public, "n1", "ru").await {
        Answer::Llm { text } => {
            assert!(text.len() <= 350, "{}", text.len());
            assert!(text.ends_with("слово"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [("ask".to_string(), "public".to_string())]
    );
}

#[tokio::test]
async fn llm_down_falls_back_to_search_with_the_same_scope() {
    let hits = json!([
        hit("Ток", "Ток — движение зарядов. Измеряется в амперах."),
        hit(
            "Напряжение",
            "Напряжение — разность потенциалов! Ещё текст."
        ),
        hit("Сопротивление", "Без точки в конце"),
        hit("Лишний", "Четвёртый"),
    ]);
    let (url, seen) = core((503, json!({"error": "llm unavailable"})), hits).await;
    let a = Answerer::new(CoreClient::new(&url, TOKEN));
    match a.answer("q", Scope::All, "n1", "ru").await {
        Answer::Hits { text, hits } => {
            assert!(text.starts_with("LLM недоступна. Найдено:"), "{text}");
            assert!(text.contains("1. Ток: Ток — движение зарядов."), "{text}");
            assert!(
                text.contains("2. Напряжение: Напряжение — разность потенциалов!"),
                "{text}"
            );
            assert!(
                text.contains("3. Сопротивление: Без точки в конце"),
                "{text}"
            );
            assert!(!text.contains("Лишний"), "{text}");
            assert_eq!(hits.len(), 3);
            assert_eq!(hits[0].title, "Ток");
            assert_eq!(
                hits[0].text,
                "Ток — движение зарядов. Измеряется в амперах."
            );
        }
        other => panic!("{other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], ("ask".to_string(), "all".to_string()));
    assert_eq!(seen[1], ("search".to_string(), "all".to_string()));
}

#[tokio::test]
async fn nothing_found() {
    let (url, _) = core((503, json!({})), json!([])).await;
    let a = Answerer::new(CoreClient::new(&url, TOKEN));
    assert_eq!(
        a.answer("q", Scope::All, "n", "en").await,
        Answer::Nothing {
            text: "Nothing found in the library.".into()
        }
    );
}

#[tokio::test]
async fn core_down() {
    let a = Answerer::new(CoreClient::new("http://127.0.0.1:1", TOKEN));
    assert!(matches!(
        a.answer("q", Scope::All, "n", "en").await,
        Answer::CoreDown { .. }
    ));
}

#[test]
fn core_client_takes_a_ca_file() {
    let pem = include_bytes!("fixtures/test-ca.crt");
    assert!(CoreClient::with_ca("https://rustmad.home", TOKEN, pem).is_ok());
    assert!(CoreClient::with_ca("https://rustmad.home", TOKEN, b"not a cert").is_err());
}
