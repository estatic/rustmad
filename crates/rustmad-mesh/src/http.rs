//! HTTP of the mesh component. Everything except `/health` needs the component token.

use crate::journal::Entry;
use crate::settings::Settings;
use crate::transport::LinkStatus;
use crate::AppState;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn router(state: Arc<AppState>) -> Router {
    let token = state.cfg.token.clone();
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/api/settings", get(settings_get).put(settings_put))
        .route("/api/status", get(status))
        .route("/api/journal", get(journal))
        .route("/ui/", get(crate::ui::page))
        .route("/static/{name}", get(crate::ui::static_file))
        .with_state(state);
    rustmad_component::auth::require_token(app, token, "/health")
}

async fn settings_get(State(s): State<Arc<AppState>>) -> Json<Settings> {
    Json(s.settings.get())
}

/// Checks a settings change; the message names the field.
pub fn validate(s: &Settings) -> Result<(), String> {
    if !(50..=200).contains(&s.packet_bytes) {
        return Err("packet_bytes must be 50..=200".into());
    }
    if !(1..=10).contains(&s.max_packets) {
        return Err("max_packets must be 1..=10".into());
    }
    let positive = [
        ("per_node_interval_secs", s.per_node_interval_secs),
        ("packets_per_min", u64::from(s.packets_per_min)),
        ("packet_gap_secs", s.packet_gap_secs),
        ("session_ttl_secs", s.session_ttl_secs),
        ("log_days", u64::from(s.log_days)),
    ];
    for (name, v) in positive {
        if v == 0 {
            return Err(format!("{name} must be > 0"));
        }
    }
    Ok(())
}

async fn settings_put(
    State(s): State<Arc<AppState>>,
    body: Result<Json<Settings>, axum::extract::rejection::JsonRejection>,
) -> (StatusCode, Json<Value>) {
    let Ok(Json(new)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid settings JSON"})),
        );
    };
    if let Err(e) = validate(&new) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e })));
    }
    // Pins are learned from the air, not set by the page: keep them for nodes still allowed.
    let saved = s.settings.update(|cur| {
        let mut pins = std::mem::take(&mut cur.pins);
        pins.retain(|n, _| new.allow.contains(n));
        *cur = Settings { pins, ..new };
    });
    match saved {
        Ok(saved) => (
            StatusCode::OK,
            Json(serde_json::to_value(saved).unwrap_or_default()),
        ),
        Err(e) => {
            eprintln!("rustmad-mesh: settings: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "cannot save settings"})),
            )
        }
    }
}

/// The link and the node for the page.
pub fn status_json(link: &LinkStatus, s: &Settings) -> Value {
    let (state, node, nodes, error) = match link {
        LinkStatus::Up(i) => (
            "up",
            json!({"num": i.num, "long_name": i.long_name, "short_name": i.short_name, "firmware": i.firmware}),
            json!(i
                .nodes
                .iter()
                .map(
                    |n| json!({"num": n.num, "long_name": n.long_name, "short_name": n.short_name})
                )
                .collect::<Vec<_>>()),
            Value::Null,
        ),
        LinkStatus::Down(e) => ("down", Value::Null, json!([]), json!(e)),
    };
    json!({
        "link": state, "error": error, "node": node, "nodes": nodes,
        "enabled": s.enabled, "mode": s.mode,
    })
}

async fn status(State(s): State<Arc<AppState>>) -> Json<Value> {
    let link = s.link.borrow().clone();
    Json(status_json(&link, &s.settings.get()))
}

#[derive(Deserialize)]
struct JournalQuery {
    n: Option<usize>,
}

async fn journal(
    State(s): State<Arc<AppState>>,
    Query(q): Query<JournalQuery>,
) -> Json<Vec<Entry>> {
    Json(s.journal.tail(q.n.unwrap_or(50).min(500)))
}
