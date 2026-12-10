//! `/mesh/search` and `/mesh/ask`: the core side of the mesh BBS component.
//! Own token (not the API token); the search scope is applied here.

use crate::chat::ChatClient;
use crate::http::AppState;
use crate::search::{Scope, DEFAULT_COLLECTION, DEFAULT_TOP_K};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Session prefix of mesh questions in ZeroClaw.
const SESSION_PREFIX: &str = "mesh-";
/// Shortest accepted token.
const MIN_TOKEN: usize = 32;

pub struct MeshApi {
    token: String,
    all: Arc<ChatClient>,
    public: Arc<ChatClient>,
    timeout: Duration,
}

impl MeshApi {
    /// `all` answers from the whole base, `public` from public sources only.
    pub fn new(
        token: String,
        all: Arc<ChatClient>,
        public: Arc<ChatClient>,
        timeout: Duration,
    ) -> Self {
        Self {
            token,
            all,
            public,
            timeout,
        }
    }

    pub fn token(&self) -> &str {
        &self.token
    }
}

/// The mesh token from its file. No file or a short token — `None` (mesh routes off).
pub fn load_token(path: &Path) -> Option<String> {
    let t = std::fs::read_to_string(path).ok()?.trim().to_string();
    (t.len() >= MIN_TOKEN).then_some(t)
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn parse_scope(s: Option<&str>) -> Result<Scope, String> {
    s.map_or(Ok(Scope::All), |s| {
        s.parse::<Scope>().map_err(|e| e.to_string())
    })
}

#[derive(Deserialize)]
pub struct SearchParams {
    q: Option<String>,
    top_k: Option<u64>,
    scope: Option<String>,
}

/// `GET /mesh/search?q=&scope=&top_k=` → `{"hits": [...]}`.
pub async fn search(State(state): State<AppState>, Query(p): Query<SearchParams>) -> Response {
    let scope = match parse_scope(p.scope.as_deref()) {
        Ok(s) => s,
        Err(m) => return error(StatusCode::BAD_REQUEST, &m),
    };
    let q = p.q.unwrap_or_default();
    let top_k = p.top_k.unwrap_or(DEFAULT_TOP_K);
    match state
        .search()
        .search_scoped(&q, top_k, DEFAULT_COLLECTION, scope)
        .await
    {
        Ok(hits) => Json(json!({ "hits": hits })).into_response(),
        Err(crate::search::SearchError::InvalidParams(m)) => error(StatusCode::BAD_REQUEST, &m),
        Err(e) => {
            eprintln!("rustmad-core: /mesh/search: {e}");
            error(StatusCode::BAD_GATEWAY, "search unavailable")
        }
    }
}

#[derive(Deserialize)]
pub struct AskBody {
    question: String,
    scope: Option<String>,
    session: Option<String>,
}

/// `POST /mesh/ask` → `{"answer"}`; the LLM is down or slow — 503 `llm unavailable`.
pub async fn ask(
    State(state): State<AppState>,
    body: Result<Json<AskBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(mesh) = state.mesh() else {
        return error(StatusCode::NOT_FOUND, "not found");
    };
    let Ok(Json(body)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "body must be JSON {question, scope, session}",
        );
    };
    let scope = match parse_scope(body.scope.as_deref()) {
        Ok(s) => s,
        Err(m) => return error(StatusCode::BAD_REQUEST, &m),
    };
    let client = match scope {
        Scope::All => &mesh.all,
        Scope::Public => &mesh.public,
    };
    let session = body.session.map(|s| format!("{SESSION_PREFIX}{s}"));
    match tokio::time::timeout(mesh.timeout, client.ask(&body.question, session.as_deref())).await {
        Ok(Ok(reply)) => Json(json!({ "answer": reply.answer })).into_response(),
        Ok(Err(crate::chat::ChatError::InvalidParams(m))) => error(StatusCode::BAD_REQUEST, &m),
        Ok(Err(e)) => {
            eprintln!("rustmad-core: /mesh/ask: {e}");
            error(StatusCode::SERVICE_UNAVAILABLE, "llm unavailable")
        }
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "llm unavailable"),
    }
}
