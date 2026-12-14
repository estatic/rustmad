#![allow(dead_code)]
//! An in-memory maps component with `/api/sync/regions` and `/api/sync/adopt`.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub const MAPS_TOKEN: &str = "maps-token-0123456789abcdef01234567";

#[derive(Default)]
pub struct Data {
    pub regions: Value,
    pub adopted: Vec<Value>,
}

pub type Shared = Arc<Mutex<Data>>;

/// `regions`: the body of `/api/sync/regions`.
pub async fn start(regions: Value) -> (String, Shared) {
    let data: Shared = Arc::new(Mutex::new(Data {
        regions,
        adopted: vec![],
    }));
    let app = Router::new()
        .route("/api/sync/regions", get(list))
        .route("/api/sync/adopt", post(adopt))
        .with_state(data.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{a}"), data)
}

fn auth(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {MAPS_TOKEN}"))
}

async fn list(State(d): State<Shared>, h: HeaderMap) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(d.lock().unwrap().regions.clone()).into_response()
}

async fn adopt(State(d): State<Shared>, h: HeaderMap, Json(v): Json<Value>) -> Response {
    if !auth(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    d.lock().unwrap().adopted.push(v);
    Json(json!({"ok": true})).into_response()
}

/// A region entry as the maps component lists it.
pub fn region(id: &str, pbf: bool) -> Value {
    json!({"id": id, "tiles": format!("tiles/{id}.pmtiles"),
           "pbf": if pbf { Some(format!("pbf/{id}.osm.pbf")) } else { None }})
}

pub fn regions(zoom: u8, routing: bool, running: bool, list: Vec<Value>) -> Value {
    json!({"max_zoom": zoom, "routing": routing, "sea": false, "running": running, "regions": list})
}
