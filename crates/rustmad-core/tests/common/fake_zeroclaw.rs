//! Поддельный шлюз ZeroClaw: `GET /ws/chat` (WebSocket, протокол `zeroclaw.v1`).
//! Пишет запросы в журнал и отвечает по сценарию. История — по `session_id`,
//! как у настоящего шлюза: ответ `Recall` возвращает прошлые реплики сессии.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Что шлюз делает с соединением.
#[derive(Clone)]
pub enum Reply {
    /// Кадры `thinking`, `chunk`, затем `done` с `full_response` и `model`.
    Answer { text: String, model: String },
    /// Ответ — все прошлые реплики этой сессии через `|`.
    Recall,
    /// Кадр `error` с текстом.
    Error(String),
    /// Кадр `approval_request` (ответа rustmad шлюз не ждёт).
    Approval,
    /// Отказ на этапе HTTP (до upgrade): код и JSON.
    Http(u16, Value),
    /// Соединение закрывается без `done`.
    Close,
    /// Сообщение принято, ответа нет (зависший шлюз).
    Hang,
}

/// Один принятый запрос.
#[derive(Clone, Debug)]
pub struct Seen {
    pub agent: Option<String>,
    pub session_id: Option<String>,
    pub authorization: Option<String>,
    pub protocol: Option<String>,
    /// Текстовые кадры клиента (JSON).
    pub frames: Vec<Value>,
}

#[derive(Clone)]
struct Fake {
    reply: Reply,
    seen: Arc<Mutex<Vec<Seen>>>,
    history: Arc<Mutex<HashMap<String, Vec<String>>>>,
}

pub struct FakeZeroclaw {
    pub uri: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl FakeZeroclaw {
    pub async fn start(reply: Reply) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake {
            reply,
            seen: seen.clone(),
            history: Arc::default(),
        };
        let app = Router::new()
            .route("/ws/chat", get(ws_chat))
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            uri: format!("http://{addr}"),
            seen,
        }
    }

    /// Запросы, которые дошли до шлюза (включая отказы на этапе HTTP).
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

async fn ws_chat(
    State(fake): State<Fake>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let h = |n: &str| {
        headers
            .get(n)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    };
    let seen = Seen {
        agent: q.get("agent").cloned(),
        session_id: q.get("session_id").cloned(),
        authorization: h("authorization"),
        protocol: h("sec-websocket-protocol"),
        frames: Vec::new(),
    };
    let idx = {
        let mut s = fake.seen.lock().unwrap();
        s.push(seen);
        s.len() - 1
    };
    if let Reply::Http(code, body) = &fake.reply {
        return (StatusCode::from_u16(*code).unwrap(), Json(body.clone())).into_response();
    }
    let session = q.get("session_id").cloned();
    ws.protocols(["zeroclaw.v1"])
        .on_upgrade(move |socket| run(socket, fake, idx, session))
}

async fn send(ws: &mut WebSocket, v: Value) {
    let _ = ws.send(Message::Text(v.to_string().into())).await;
}

async fn run(mut ws: WebSocket, fake: Fake, idx: usize, session: Option<String>) {
    send(
        &mut ws,
        json!({"type": "session_start", "session_id": session}),
    )
    .await;
    while let Some(Ok(msg)) = ws.recv().await {
        let Message::Text(t) = msg else { continue };
        let v: Value = serde_json::from_str(&t).unwrap_or(Value::Null);
        fake.seen.lock().unwrap()[idx].frames.push(v.clone());
        match v["type"].as_str() {
            Some("connect") => send(&mut ws, json!({"type": "connected"})).await,
            Some("message") => {
                let content = v["content"].as_str().unwrap_or_default().to_string();
                let (text, model) = match &fake.reply {
                    Reply::Answer { text, model } => (text.clone(), model.clone()),
                    Reply::Recall => {
                        let key = session.clone().unwrap_or_default();
                        let mut h = fake.history.lock().unwrap();
                        let prev = h.entry(key).or_default();
                        let out = prev.join("|");
                        prev.push(content);
                        (out, "m".to_string())
                    }
                    Reply::Error(m) => {
                        send(&mut ws, json!({"type": "error", "message": m})).await;
                        return;
                    }
                    Reply::Approval => {
                        send(&mut ws, json!({"type": "approval_request", "id": "a1"})).await;
                        continue;
                    }
                    Reply::Close => return,
                    Reply::Hang => {
                        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                        return;
                    }
                    Reply::Http(..) => unreachable!(),
                };
                send(&mut ws, json!({"type": "thinking", "content": "…"})).await;
                send(&mut ws, json!({"type": "chunk", "content": text})).await;
                send(
                    &mut ws,
                    json!({"type": "done", "full_response": text, "model": model}),
                )
                .await;
            }
            _ => {}
        }
    }
}
