//! HTTP of the sync component. `/health` and `/.well-known/rustmad` are open; `/api/*`
//! needs the component token.

use crate::AppState;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

pub const WELL_KNOWN: &str = "/.well-known/rustmad";

pub fn router(state: Arc<AppState>) -> Router {
    let token = state.cfg.token.clone();
    let api = Router::new()
        .route("/api/state", get(api_state))
        .with_state(state.clone());
    let api = rustmad_component::auth::require_token(api, token, "/health");
    Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true})) }))
        .route(WELL_KNOWN, get(well_known))
        .with_state(state)
        .merge(api)
}

/// What any LAN device may learn: name, version, protocol. Nothing else.
async fn well_known(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "app": "rustmad",
        "name": s.cfg.node_name,
        "version": crate::VERSION,
        "sync": crate::SYNC_PROTOCOL,
    }))
}

async fn api_state(State(_s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"peer": null}))
}
