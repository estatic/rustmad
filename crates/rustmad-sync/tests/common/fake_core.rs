#![allow(dead_code)]
//! An in-memory core with the `/ops/sync/*` routes the sync component uses.

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const CORE_TOKEN: &str = "core-sync-token-0123456789abcdef0123";

#[derive(Default)]
pub struct Data {
    pub model: String,
    pub dim: u64,
    /// collection → points ({"id","vector","payload"})
    pub points: HashMap<String, Vec<Value>>,
    /// lines received by POST /ops/sync/points
    pub posted: usize,
    pub adopted: Vec<(String, bool)>,
}

pub type Shared = Arc<Mutex<Data>>;

pub fn point(id: u64, series: &[&str]) -> Value {
    let sources: Vec<Value> = series
        .iter()
        .map(|s| json!({"series": s, "url": s}))
        .collect();
    json!({"id": id, "vector": [1.0, 0.0, 0.0, 0.0], "payload": {"text": "t", "sources": sources}})
}

fn auth(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {CORE_TOKEN}"))
}

fn series_of(p: &Value) -> Vec<String> {
    p["payload"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["series"].as_str().unwrap().to_string())
        .collect()
}

pub async fn start(model: &str, points: Vec<Value>) -> (String, Shared) {
    let data: Shared = Arc::new(Mutex::new(Data {
        model: model.into(),
        dim: 4,
        points: HashMap::from([("library".to_string(), points)]),
        ..Default::default()
    }));
    let app = Router::new()
        .route("/ops/sync/info", get(info))
        .route("/ops/sync/series", get(series))
        .route("/ops/sync/points", get(export).post(import))
        .route("/ops/sync/adopt", post(adopt))
        .with_state(data.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{a}"), data)
}

async fn info(State(d): State<Shared>, h: HeaderMap) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let d = d.lock().unwrap();
    let cols: Vec<&String> = d.points.keys().collect();
    Json(json!({"embed_model": d.model, "embed_dim": d.dim, "collections": cols})).into_response()
}

async fn series(
    State(d): State<Shared>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let d = d.lock().unwrap();
    let mut out: Vec<String> = d.points[&q["collection"]]
        .iter()
        .flat_map(series_of)
        .collect();
    out.sort();
    out.dedup();
    Json(json!({"series": out})).into_response()
}

async fn export(
    State(d): State<Shared>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let d = d.lock().unwrap();
    let mut body = String::new();
    for p in &d.points[&q["collection"]] {
        if series_of(p).contains(&q["series"]) {
            body.push_str(&p.to_string());
            body.push('\n');
        }
    }
    body.into_response()
}

async fn import(
    State(d): State<Shared>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut d = d.lock().unwrap();
    let hv = |k: &str| {
        h.get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    if hv("x-embed-model") != d.model || hv("x-embed-dim") != d.dim.to_string() {
        return StatusCode::CONFLICT.into_response();
    }
    let mut inserted = 0;
    let lines: Vec<Value> = body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    d.posted += lines.len();
    let col = d.points.entry(q["collection"].clone()).or_default();
    for p in lines {
        if !col.iter().any(|x| x["id"] == p["id"]) {
            col.push(p);
            inserted += 1;
        }
    }
    Json(json!({"inserted": inserted, "merged": 0})).into_response()
}

async fn adopt(State(d): State<Shared>, h: HeaderMap, Json(v): Json<Value>) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    d.lock().unwrap().adopted.push((
        v["name"].as_str().unwrap().into(),
        v["indexed"].as_bool().unwrap(),
    ));
    Json(json!({"ok": true})).into_response()
}
