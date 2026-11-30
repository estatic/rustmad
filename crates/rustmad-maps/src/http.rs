//! HTTP of the maps component. Everything except `/health` needs the component token.

use crate::AppState;
use axum::routing::get;
use axum::{Json, Router};
use std::sync::Arc;

pub fn router(state: Arc<AppState>) -> Router {
    let token = state.cfg.token.clone();
    let app = Router::new()
        .route(
            "/health",
            get(|| async { Json(serde_json::json!({ "ok": true })) }),
        )
        .route("/api/state", get(api_state))
        .with_state(state);
    rustmad_component::auth::require_token(app, token, "/health")
}

async fn api_state() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "state": "idle" }))
}
