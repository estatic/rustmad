//! HTTP of the sync component. `/health` and `/.well-known/rustmad` are open; `/api/*`
//! needs the component token.

use crate::peer::{self, Peer};
use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub const WELL_KNOWN: &str = "/.well-known/rustmad";

pub fn router(state: Arc<AppState>) -> Router {
    let token = state.cfg.token.clone();
    let api = Router::new()
        .route("/api/state", get(api_state))
        .route("/api/pair/code", post(api_pair_code))
        .with_state(state.clone());
    let api = rustmad_component::auth::require_token(api, token, "/health");
    let peer = Router::new()
        .route("/sync/ping", get(sync_ping).post(sync_ping))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::sign::require_peer,
        ))
        .with_state(state.clone());
    Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true})) }))
        .route(WELL_KNOWN, get(well_known))
        .route("/sync/pair", post(sync_pair))
        .with_state(state)
        .merge(api)
        .merge(peer)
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

async fn api_state(State(s): State<Arc<AppState>>) -> Json<Value> {
    let p = peer::load(&s.cfg.peer_file);
    Json(
        json!({"peer": p.map(|p| json!({"name": p.name, "url": p.url, "paired_at": p.paired_at}))}),
    )
}

/// "Allow a new node" in the UI: a one-time code for 10 minutes.
async fn api_pair_code(State(s): State<Arc<AppState>>) -> Json<Value> {
    let code = s.codes.issue(std::time::Instant::now());
    Json(json!({"code": code, "expires_in": crate::pair::TTL.as_secs()}))
}

#[derive(Deserialize)]
struct PairReq {
    code: String,
    name: String,
    url: String,
}

fn err(status: StatusCode, word: &str) -> Response {
    (status, Json(json!({"error": word}))).into_response()
}

/// A new node redeems the code and gets the pair key. v1: one peer.
async fn sync_pair(State(s): State<Arc<AppState>>, Json(req): Json<PairReq>) -> Response {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
        return err(StatusCode::BAD_REQUEST, "name");
    }
    if !req.url.starts_with("https://") || req.url.len() > 256 {
        return err(StatusCode::BAD_REQUEST, "url");
    }
    let _g = s.peer_lock.lock().await;
    if peer::load(&s.cfg.peer_file).is_some() {
        return err(StatusCode::CONFLICT, "paired");
    }
    if let Err(e) = s.codes.redeem(&req.code, std::time::Instant::now()) {
        return err(StatusCode::UNAUTHORIZED, e.word());
    }
    let mut key = [0u8; 32];
    if getrandom::getrandom(&mut key).is_err() {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "random");
    }
    let p = Peer {
        name: name.to_string(),
        url: req.url,
        key,
        cert_sha256: None,
        paired_at: peer::now_secs(),
    };
    if let Err(e) = peer::save(&s.cfg.peer_file, &p) {
        eprintln!("rustmad-sync: peer file: {e}");
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store");
    }
    eprintln!("rustmad-sync: paired with {}", p.name);
    Json(json!({"key": p.key_hex(), "name": s.cfg.node_name})).into_response()
}

/// A signed "are you there": the scheduler checks the peer with it.
async fn sync_ping(State(s): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"ok": true, "name": s.cfg.node_name}))
}
