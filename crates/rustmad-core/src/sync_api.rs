//! `/ops/sync/*`: the index part of node sync (the `rustmad-sync` component). Opened only
//! by `sync_ops_token` (see `http::require_token`). Works with both index backends:
//! points move by source series, with their vectors; a point that is already here gets
//! the new sources merged into its payload, never replaced.

use crate::http::AppState;
use crate::qdrant::{is_valid_collection_name, Point, PointId, Schema, DENSE};
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// Points per page when reading a series.
const PAGE: u64 = 256;
/// The largest import body (one batch of points).
const MAX_IMPORT: usize = 64 << 20;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/ops/sync/info", get(info))
        .route("/ops/sync/series", get(series))
        .route(
            "/ops/sync/points",
            get(export)
                .post(import)
                .layer(DefaultBodyLimit::max(MAX_IMPORT)),
        )
        .route("/ops/sync/adopt", post(adopt))
}

fn fail(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({"error": msg.into()}))).into_response()
}

fn store_err(e: crate::qdrant::QdrantError) -> Response {
    fail(StatusCode::BAD_GATEWAY, e.to_string())
}

async fn info(State(s): State<AppState>) -> Response {
    let search = s.search_service();
    let cols = match search.store().list_collections().await {
        Ok(c) => c,
        Err(e) => return store_err(e),
    };
    Json(json!({
        "embed_model": search.embedder().model(),
        "embed_dim": s.embed_dim(),
        "collections": cols,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct ColQ {
    collection: String,
}

/// Every source series in the collection, sorted, each once.
async fn series(State(s): State<AppState>, Query(q): Query<ColQ>) -> Response {
    if !is_valid_collection_name(&q.collection) {
        return fail(StatusCode::BAD_REQUEST, "collection");
    }
    let store = s.search_service().store();
    let mut out = BTreeSet::new();
    let mut offset = None;
    loop {
        let (page, next) = match store
            .scroll_payload(&q.collection, 1024, offset, &["sources"])
            .await
        {
            Ok(p) => p,
            Err(e) => return store_err(e),
        };
        for p in page {
            for src in p.payload["sources"].as_array().into_iter().flatten() {
                if let Some(sr) = src["series"].as_str() {
                    out.insert(sr.to_string());
                }
            }
        }
        match next {
            Some(n) => offset = Some(n),
            None => break,
        }
    }
    Json(json!({"series": out})).into_response()
}

#[derive(Deserialize)]
struct SeriesQ {
    collection: String,
    series: String,
}

/// NDJSON: `{"id","vector","payload"}` per point of the series (dense vector only).
async fn export(State(s): State<AppState>, Query(q): Query<SeriesQ>) -> Response {
    if !is_valid_collection_name(&q.collection) {
        return fail(StatusCode::BAD_REQUEST, "collection");
    }
    let using = match s
        .search_service()
        .store()
        .collection_schema(&q.collection)
        .await
    {
        Ok(Schema::Hybrid) => Some(DENSE),
        Ok(Schema::Dense) => None,
        Err(e) => return store_err(e),
    };
    let st = (s, q, None::<PointId>, false);
    let stream = futures_util::stream::unfold(st, move |(s, q, offset, done)| async move {
        if done {
            return None;
        }
        let store = s.search_service().store();
        let page = store
            .scroll_series(&q.collection, &q.series, PAGE, offset, &[])
            .await;
        let (points, next) = match page {
            Ok(p) => p,
            Err(e) => {
                return Some((
                    Err(std::io::Error::other(e.to_string())),
                    (s, q, None, true),
                ))
            }
        };
        let ids: Vec<PointId> = points.into_iter().map(|p| p.id).collect();
        let mut buf = Vec::new();
        if !ids.is_empty() {
            match store.get_vectors(&q.collection, &ids, using).await {
                Ok(vs) => {
                    for (id, vector, payload) in vs {
                        let line = json!({"id": id, "vector": vector, "payload": payload});
                        buf.extend_from_slice(line.to_string().as_bytes());
                        buf.push(b'\n');
                    }
                }
                Err(e) => {
                    return Some((
                        Err(std::io::Error::other(e.to_string())),
                        (s, q, None, true),
                    ))
                }
            }
        }
        let done = next.is_none();
        Some((
            Ok::<_, std::io::Error>(Bytes::from(buf)),
            (s, q, next, done),
        ))
    });
    (
        [("content-type", "application/x-ndjson")],
        Body::from_stream(stream),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Line {
    id: PointId,
    vector: Vec<f32>,
    payload: Value,
}

/// The key of a source inside a point: the same series and url is the same source.
fn source_key(v: &Value) -> (String, String) {
    (
        v["series"].as_str().unwrap_or("").to_string(),
        v["url"].as_str().unwrap_or("").to_string(),
    )
}

/// Imports a batch. Refused whole (nothing written) when the model or the vector size
/// differs (409) or a line is bad (400).
async fn import(
    State(s): State<AppState>,
    Query(q): Query<ColQ>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_valid_collection_name(&q.collection) {
        return fail(StatusCode::BAD_REQUEST, "collection");
    }
    let search = s.search_service();
    let dim = s.embed_dim();
    let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("");
    if h("x-embed-model") != search.embedder().model() || h("x-embed-dim") != dim.to_string() {
        return fail(StatusCode::CONFLICT, "embed model or dimension differs");
    }
    let mut lines = Vec::new();
    for (n, raw) in body.split(|b| *b == b'\n').enumerate() {
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(l) = serde_json::from_slice::<Line>(raw) else {
            return fail(StatusCode::BAD_REQUEST, format!("line {}", n + 1));
        };
        if l.vector.len() as u64 != dim
            || !l.vector.iter().all(|x| x.is_finite())
            || !l.payload["sources"].is_array()
        {
            return fail(StatusCode::BAD_REQUEST, format!("line {}", n + 1));
        }
        lines.push(l);
    }
    let store = search.store();
    let schema = match store.ensure_collection(&q.collection, dim).await {
        Ok(sc) => sc,
        Err(e) => return store_err(e),
    };
    let ids: Vec<PointId> = lines.iter().map(|l| l.id.clone()).collect();
    let existing = match store.get_points(&q.collection, &ids).await {
        Ok(p) => p,
        Err(e) => return store_err(e),
    };
    let (mut new_points, mut updates) = (Vec::new(), Vec::new());
    for l in lines {
        if let Some(have) = existing.iter().find(|p| p.id == l.id) {
            let mut sources = have.payload["sources"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let known: BTreeSet<_> = sources.iter().map(source_key).collect();
            let before = sources.len();
            for src in l.payload["sources"].as_array().into_iter().flatten() {
                if !known.contains(&source_key(src)) {
                    sources.push(src.clone());
                }
            }
            if sources.len() != before {
                updates.push((l.id, json!({"sources": sources})));
            }
        } else {
            let sparse = (schema == Schema::Hybrid).then(|| {
                let titles: Vec<&str> = l.payload["sources"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s["title"].as_str())
                    .collect();
                crate::lexical::doc_vector(l.payload["text"].as_str().unwrap_or(""), &titles)
            });
            new_points.push(Point {
                id: l.id,
                vector: l.vector,
                payload: l.payload,
                sparse,
            });
        }
    }
    let (inserted, merged) = (new_points.len(), updates.len());
    if !new_points.is_empty() {
        if let Err(e) = store.upsert(&q.collection, new_points).await {
            return store_err(e);
        }
    }
    if !updates.is_empty() {
        if let Err(e) = store.set_payloads(&q.collection, updates).await {
            return store_err(e);
        }
    }
    Json(json!({"inserted": inserted, "merged": merged})).into_response()
}

#[derive(Deserialize)]
struct AdoptReq {
    name: String,
    #[serde(default)]
    indexed: bool,
}

/// A received upload gets its files-manifest entry (see `FileStore::adopt`).
async fn adopt(State(s): State<AppState>, Json(r): Json<AdoptReq>) -> Response {
    use crate::files::FileError;
    let Some(files) = s.files() else {
        return fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "uploads are not configured",
        );
    };
    match files.adopt(&r.name, r.indexed) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(FileError::NotFound) => fail(StatusCode::NOT_FOUND, "no such file"),
        Err(e @ (FileError::BadName | FileError::BadType)) => {
            fail(StatusCode::BAD_REQUEST, e.to_string())
        }
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}
