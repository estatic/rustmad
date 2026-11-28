//! Компонент-пример `hello` как библиотека (фича `example`): его используют пример
//! `examples/hello.rs` и приёмочный тест ядра.
//!
//! - меню «Привет» (клавиша `h`), страница-фрагмент `/ui/`;
//! - `GET /api/echo?…` — параметры запроса как JSON; `POST /api/echo` — тело запроса;
//! - MCP: `echo` (чтение), `save` (запись), ресурс `saved`;
//! - событие `tick` (см. [`spawn_ticks`]).

use crate::mcp::Server;
use crate::presence::Presence;
use crate::Manifest;
use axum::extract::Query;
use axum::response::Html;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::task::JoinHandle;

pub const FRAGMENT: &str = "<h2>Привет из компонента</h2>\n<p>Это компонент-пример rustmad.</p>";

/// Манифест `hello` для адреса `base_url`.
pub fn manifest(base_url: &str) -> Manifest {
    serde_json::from_value(json!({
        "contract": 1, "id": "hello", "name": "Привет", "version": env!("CARGO_PKG_VERSION"),
        "base_url": base_url, "health": "/health",
        "menu": [{"label": "Привет", "path": "/", "key": "h", "order": 90}],
        "ui": {"pages": "/ui", "static": "/static"},
        "mcp": {"path": "/mcp"},
        "events": [{"name": "tick", "description": "Счётчик."}]
    }))
    .expect("hello manifest is valid")
}

/// HTTP-приложение `hello`, закрытое токеном (кроме `/health`).
pub fn hello_app(token: String) -> Router {
    let saved: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = saved.clone();
    let text_schema =
        json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]});
    let mcp = Server::new(
        "hello",
        "Компонент-пример. hello_echo повторяет текст; hello_save запоминает текст (нужно подтверждение человека).",
    )
    .tool("echo", "Повторить текст.", text_schema.clone(), true, |args: Value| {
        Box::pin(async move { Ok(args["text"].as_str().unwrap_or("").to_string()) })
    })
    .tool("save", "Запомнить текст.", text_schema, false, move |args: Value| {
        let saved = s2.clone();
        Box::pin(async move {
            let t = args["text"].as_str().ok_or("text is required")?.to_string();
            let mut g = saved.lock().unwrap_or_else(|p| p.into_inner());
            g.push(t);
            Ok(format!("сохранено, всего {}", g.len()))
        })
    })
    .resource("saved", "Сохранённые тексты", move || {
        let saved = saved.clone();
        Box::pin(async move {
            let g = saved.lock().unwrap_or_else(|p| p.into_inner());
            Ok(g.join("\n"))
        })
    });

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/ui/", get(|| async { Html(FRAGMENT) }))
        .route(
            "/api/echo",
            get(|Query(q): Query<BTreeMap<String, String>>| async move { Json(json!(q)) })
                .post(|Json(v): Json<Value>| async move { Json(v) }),
        )
        .merge(mcp.router());
    crate::auth::require_token(app, token, "/health")
}

/// Событие `tick` с растущим счётчиком каждые `every`.
pub fn spawn_ticks(p: Arc<Presence>, every: Duration) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut n: u64 = 0;
        loop {
            tokio::time::sleep(every).await;
            n += 1;
            if let Err(e) = p.publish_event("tick", json!({ "n": n })).await {
                eprintln!("hello: tick: {e}");
            }
        }
    })
}
