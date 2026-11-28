//! Каркас MCP-сервера компонента (JSON-RPC 2.0 поверх HTTP, `POST /mcp`):
//! `initialize`, `tools/list` (с `annotations.readOnlyHint`), `tools/call`,
//! `resources/list`, `resources/read`.

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

const PROTOCOL_VERSION: &str = "2024-11-05";

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type ToolFn = Arc<dyn Fn(Value) -> BoxFuture<Result<String, String>> + Send + Sync>;
type ResourceFn = Arc<dyn Fn() -> BoxFuture<Result<String, String>> + Send + Sync>;

struct Tool {
    spec: Value,
    handler: ToolFn,
}

struct Resource {
    uri: String,
    name: String,
    handler: ResourceFn,
}

pub struct Server {
    name: String,
    instructions: String,
    tools: Vec<(String, Tool)>,
    resources: Vec<Resource>,
}

impl Server {
    pub fn new(name: &str, instructions: &str) -> Self {
        Self {
            name: name.into(),
            instructions: instructions.into(),
            tools: Vec::new(),
            resources: Vec::new(),
        }
    }

    /// Инструмент. `read_only = false` — ядро выполнит его только после подтверждения человеком.
    /// `Err(текст)` обработчика — результат с `isError: true`.
    pub fn tool(
        mut self,
        name: &str,
        description: &str,
        input_schema: Value,
        read_only: bool,
        handler: impl Fn(Value) -> BoxFuture<Result<String, String>> + Send + Sync + 'static,
    ) -> Self {
        let spec = json!({
            "name": name,
            "description": description,
            "inputSchema": input_schema,
            "annotations": {"readOnlyHint": read_only}
        });
        self.tools.push((
            name.into(),
            Tool {
                spec,
                handler: Arc::new(handler),
            },
        ));
        self
    }

    /// Ресурс с текстом (`resources/read` → `contents[0].text`).
    pub fn resource(
        mut self,
        uri: &str,
        name: &str,
        handler: impl Fn() -> BoxFuture<Result<String, String>> + Send + Sync + 'static,
    ) -> Self {
        self.resources.push(Resource {
            uri: uri.into(),
            name: name.into(),
            handler: Arc::new(handler),
        });
        self
    }

    /// `POST /mcp`. Токен проверяет [`crate::auth::require_token`] на уровне всего приложения.
    pub fn router(self) -> Router {
        Router::new()
            .route("/mcp", post(handle))
            .with_state(Arc::new(self))
    }
}

fn ok(id: Value, result: Value) -> Response {
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}

fn err(id: Value, code: i64, message: &str) -> Response {
    Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
        .into_response()
}

fn text(t: String, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": is_error})
}

async fn handle(State(s): State<Arc<Server>>, Json(req): Json<Value>) -> Response {
    let Some(id) = req.get("id").cloned() else {
        // Нотификация: ответа нет.
        return axum::http::StatusCode::ACCEPTED.into_response();
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    match req.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => ok(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {}, "resources": {}},
                "serverInfo": {"name": s.name, "version": env!("CARGO_PKG_VERSION")},
                "instructions": s.instructions
            }),
        ),
        "tools/list" => {
            let tools: Vec<Value> = s.tools.iter().map(|(_, t)| t.spec.clone()).collect();
            ok(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let Some((_, t)) = s.tools.iter().find(|(n, _)| n == name) else {
                return ok(id, text(format!("unknown tool: {name}"), true));
            };
            let r = match (t.handler)(args).await {
                Ok(t) => text(t, false),
                Err(e) => text(e, true),
            };
            ok(id, r)
        }
        "resources/list" => {
            let list: Vec<Value> = s
                .resources
                .iter()
                .map(|r| json!({"uri": r.uri, "name": r.name}))
                .collect();
            ok(id, json!({ "resources": list }))
        }
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            let Some(r) = s.resources.iter().find(|r| r.uri == uri) else {
                return err(id, -32602, "unknown resource");
            };
            match (r.handler)().await {
                Ok(t) => ok(id, json!({"contents": [{"uri": uri, "text": t}]})),
                Err(e) => err(id, -32603, &e),
            }
        }
        _ => err(id, -32601, "method not found"),
    }
}
