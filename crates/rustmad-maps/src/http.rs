//! HTTP of the maps component. Everything except `/health` needs the component token
//! (the core adds it; `/public/*` is open to browsers through the core).

use crate::AppState;
use axum::extract::{Path as UrlPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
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
        .route("/public/tiles/{z}/{x}/{y}", get(tile))
        .route("/public/assets/{*path}", get(asset))
        .with_state(state);
    rustmad_component::auth::require_token(app, token, "/health")
}

async fn api_state() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "state": "idle" }))
}

async fn tile(
    State(s): State<Arc<AppState>>,
    UrlPath((z, x, y)): UrlPath<(String, String, String)>,
) -> Response {
    let (Ok(z), Ok(x), Ok(y)) = (z.parse::<u8>(), x.parse::<u32>(), y.parse::<u32>()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match s.tiles.get(z, x, y).await {
        crate::tiles::Lookup::Invalid => StatusCode::NOT_FOUND.into_response(),
        crate::tiles::Lookup::Missing => StatusCode::NO_CONTENT.into_response(),
        crate::tiles::Lookup::Found(t) => {
            let mut r = (
                [
                    (header::CONTENT_TYPE, "application/x-protobuf"),
                    (header::CACHE_CONTROL, "public, max-age=86400"),
                ],
                t.data,
            )
                .into_response();
            if let Some(enc) = t.encoding {
                r.headers_mut().insert(
                    header::CONTENT_ENCODING,
                    header::HeaderValue::from_static(enc),
                );
            }
            r
        }
    }
}

/// A file under `<dir>/assets/`. Only plain segments; no `..`, no hidden files.
async fn asset(State(s): State<Arc<AppState>>, UrlPath(path): UrlPath<String>) -> Response {
    let ok = !path.is_empty()
        && path.split('/').all(|seg| {
            !seg.is_empty()
                && !seg.starts_with('.')
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.@ ,+".contains(&b))
        });
    if !ok {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let file = s.cfg.dir.join("assets").join(&path);
    match tokio::fs::read(&file).await {
        Ok(body) => (
            [
                (header::CONTENT_TYPE, content_type(&path)),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            body,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "json" => "application/json",
        "pbf" => "application/x-protobuf",
        "png" => "image/png",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}
