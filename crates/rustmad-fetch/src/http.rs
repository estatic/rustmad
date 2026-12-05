//! HTTP of the fetch component. Everything except `/health` needs the component token.

use crate::task::{safe_url, Kind, Task};
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn router(state: Arc<AppState>) -> Router {
    let token = state.cfg.token.clone();
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/api/queue", get(queue))
        .route("/api/tasks/{id}", delete(cancel))
        .route("/ui/", get(crate::ui::page))
        .route("/static/{name}", get(crate::ui::static_file))
        .with_state(state.clone())
        .merge(crate::mcp::router(state));
    rustmad_component::auth::require_token(app, token, "/health")
}

/// A task for pages and tools: the link without its user info.
pub fn public_task(t: &Task) -> Value {
    let mut v = serde_json::to_value(t).unwrap_or_default();
    if let Kind::Download { url, .. } = &t.kind {
        v["url"] = safe_url(url).into();
    }
    v
}

async fn queue(State(s): State<Arc<AppState>>) -> Json<Vec<Value>> {
    Json(s.svc.snapshot().iter().map(public_task).collect())
}

async fn cancel(State(s): State<Arc<AppState>>, Path(id): Path<u64>) -> StatusCode {
    if s.svc.cancel(id) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}
