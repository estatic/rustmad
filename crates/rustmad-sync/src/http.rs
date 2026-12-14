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
        .route("/api/run", post(api_run))
        .route("/api/pair/forget", post(api_forget))
        .route("/api/wiki-check/clear", post(api_check_clear))
        .route("/ui/", get(crate::component::page))
        .route("/static/{name}", get(crate::component::static_file))
        .with_state(state.clone());
    let api = rustmad_component::auth::require_token(api, token, "/health");
    let peer = Router::new()
        .route("/sync/ping", get(sync_ping).post(sync_ping))
        .route("/sync/manifest", get(sync_manifest))
        .route("/sync/run", post(sync_run))
        .route("/sync/item/{kind}", get(sync_item))
        .route("/sync/index/info", get(index_info))
        .route("/sync/index/series", get(index_series))
        .route("/sync/index/points", get(index_points))
        .route("/sync/maps/regions", get(maps_regions))
        .route("/sync/wiki/pages", get(wiki_pages))
        .route("/sync/wiki/page", get(wiki_page).put(wiki_put))
        .route("/sync/wiki/base", get(wiki_base))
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
    let run = s.runner.progress();
    Json(json!({
        "peer": p.map(|p| json!({"name": p.name, "url": p.url, "paired_at": p.paired_at})),
        "run": run,
        "next_run": crate::component::next_run(&s),
        "wiki_check": crate::component::wiki_check(&s),
    }))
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
    // Two nodes with one name confuse people (Status, the sync page): refuse it.
    if name.to_lowercase() == s.cfg.node_name.trim().to_lowercase() {
        return err(StatusCode::BAD_REQUEST, "same-name");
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
        role: peer::Role::Issuer,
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

fn kind_cfg(s: &AppState, kind: &str) -> Option<crate::config::KindCfg> {
    s.cfg.kinds.iter().find(|k| k.kind == kind).cloned()
}

/// The items of a kind: its folder, and for models also an Ollama store (folder wins).
pub(crate) fn list_kind(
    k: &crate::config::KindCfg,
    cache: &std::path::Path,
) -> std::io::Result<Vec<crate::manifest::Item>> {
    let mut items = crate::manifest::scan(&k.kind, &k.dir, cache)?;
    if let (Some(od), "models") = (&k.ollama_dir, k.kind.as_str()) {
        for it in crate::ollama::items(od, &k.chat_models, &k.embed_models)? {
            if !items.iter().any(|i| i.id == it.id) {
                items.push(it);
            }
        }
        items.sort_by(|a, b| a.id.cmp(&b.id));
    }
    Ok(items)
}

#[derive(Deserialize)]
struct ManifestQ {
    kind: String,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// One page of the items of a kind, sorted by id.
async fn sync_manifest(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<ManifestQ>,
) -> Response {
    if !crate::manifest::valid_kind(&q.kind) {
        return err(StatusCode::BAD_REQUEST, "kind");
    }
    let Some(k) = kind_cfg(&s, &q.kind) else {
        return err(StatusCode::NOT_FOUND, "kind");
    };
    let cache = s.cfg.data_dir.join(format!("hash-cache-{}.json", q.kind));
    // The first hashing of a big kind takes long (hundreds of GB): it runs in the
    // background, the request waits a while, then the peer is told to ask again.
    let mut rx = s.scans.get(&q.kind, q.after.is_none(), move || {
        list_kind(&k, &cache)
            .map(Arc::new)
            .map_err(|e| e.to_string())
    });
    let wait = std::time::Duration::from_secs(s.cfg.manifest_wait_secs);
    let listing = match tokio::time::timeout(wait, rx.wait_for(|v| v.is_some())).await {
        Ok(Ok(v)) => v.clone(),
        _ => None,
    };
    let items = match listing {
        Some(Ok(i)) => i,
        Some(Err(e)) => {
            eprintln!("rustmad-sync: scan {}: {e}", q.kind);
            return err(StatusCode::INTERNAL_SERVER_ERROR, "scan");
        }
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "hashing", "kind": q.kind})),
            )
                .into_response()
        }
    };
    let limit = q.limit.unwrap_or(1000).clamp(1, 1000);
    let rest: Vec<_> = items
        .iter()
        .filter(|i| q.after.as_deref().is_none_or(|a| i.id.as_str() > a))
        .cloned()
        .collect();
    let more = rest.len() > limit;
    let page: Vec<_> = rest.into_iter().take(limit).collect();
    let next = if more {
        page.last().map(|i| i.id.clone())
    } else {
        None
    };
    Json(json!({"items": page, "next": next})).into_response()
}

#[derive(Deserialize)]
struct ItemQ {
    #[serde(default)]
    id: String,
}

/// The bytes of one item; `Range: bytes=N-` gives the rest from N (resume).
async fn sync_item(
    State(s): State<Arc<AppState>>,
    axum::extract::Path(kind): axum::extract::Path<String>,
    axum::extract::Query(q): axum::extract::Query<ItemQ>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(k) = kind_cfg(&s, &kind) else {
        return err(StatusCode::NOT_FOUND, "kind");
    };
    let Some(rel) = crate::manifest::valid_id(&kind, &q.id) else {
        return err(StatusCode::BAD_REQUEST, "id");
    };
    let from_ollama = || {
        k.ollama_dir
            .as_deref()
            .filter(|_| kind == "models")
            .and_then(|od| crate::ollama::resolve(od, &k.chat_models, &k.embed_models, &q.id))
    };
    let Some(path) = crate::manifest::resolve(&k.dir, &rel).or_else(from_ollama) else {
        return err(StatusCode::NOT_FOUND, "id");
    };
    let Ok(mut f) = tokio::fs::File::open(&path).await else {
        return err(StatusCode::NOT_FOUND, "id");
    };
    let Ok(md) = f.metadata().await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "io");
    };
    let size = md.len();
    let start = headers
        .get(axum::http::header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.strip_suffix('-'))
        .and_then(|v| v.parse::<u64>().ok());
    use tokio::io::AsyncSeekExt;
    let (status, from) = match start {
        Some(n) if n <= size => {
            if f.seek(std::io::SeekFrom::Start(n)).await.is_err() {
                return err(StatusCode::INTERNAL_SERVER_ERROR, "io");
            }
            (StatusCode::PARTIAL_CONTENT, n)
        }
        Some(_) => return err(StatusCode::RANGE_NOT_SATISFIABLE, "range"),
        None => (StatusCode::OK, 0),
    };
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f));
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(
        axum::http::header::CONTENT_LENGTH,
        (size - from).to_string().parse().unwrap(),
    );
    h.insert(axum::http::header::ACCEPT_RANGES, "bytes".parse().unwrap());
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            axum::http::header::CONTENT_RANGE,
            format!("bytes {from}-{}/{size}", size.saturating_sub(1))
                .parse()
                .unwrap(),
        );
    }
    r
}

/// The own core for the peer's index reads (`/ops/sync/*` with `core_token`), streamed.
async fn core_proxy(s: &AppState, path: &str) -> Response {
    if s.cfg.core_url.is_empty() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no core");
    }
    let core = crate::index::Core::new(s.http.clone(), &s.cfg.core_url, &s.cfg.core_token);
    let r = match core.req(reqwest::Method::GET, path).send().await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("rustmad-sync: core: {e}");
            return err(StatusCode::BAD_GATEWAY, "core");
        }
    };
    let status = StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let ctype = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let body = axum::body::Body::from_stream(r.bytes_stream());
    (status, [("content-type", ctype)], body).into_response()
}

fn enc(v: &str) -> String {
    percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string()
}

async fn index_info(State(s): State<Arc<AppState>>) -> Response {
    core_proxy(&s, "/ops/sync/info").await
}

#[derive(Deserialize)]
struct IndexQ {
    collection: String,
    #[serde(default)]
    series: Option<String>,
}

async fn index_series(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<IndexQ>,
) -> Response {
    if !crate::index::valid_collection(&q.collection) {
        return err(StatusCode::BAD_REQUEST, "collection");
    }
    core_proxy(
        &s,
        &format!("/ops/sync/series?collection={}", enc(&q.collection)),
    )
    .await
}

async fn index_points(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<IndexQ>,
) -> Response {
    let Some(series) = q
        .series
        .as_deref()
        .filter(|v| !v.is_empty() && v.len() <= 1024)
    else {
        return err(StatusCode::BAD_REQUEST, "series");
    };
    if !crate::index::valid_collection(&q.collection) {
        return err(StatusCode::BAD_REQUEST, "collection");
    }
    let path = format!(
        "/ops/sync/points?collection={}&series={}",
        enc(&q.collection),
        enc(series)
    );
    core_proxy(&s, &path).await
}

/// The own map regions for the peer (`/api/sync/regions` with `maps_token`).
async fn maps_regions(State(s): State<Arc<AppState>>) -> Response {
    if s.cfg.maps_url.is_empty() {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no maps");
    }
    let m = crate::maps::Maps::new(s.http.clone(), &s.cfg.maps_url, &s.cfg.maps_token);
    match m.regions().await {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            eprintln!("rustmad-sync: {e}");
            err(StatusCode::BAD_GATEWAY, "maps")
        }
    }
}

fn own_wiki(s: &AppState) -> Option<crate::wiki::WikiClient> {
    (!s.cfg.wiki_url.is_empty())
        .then(|| crate::wiki::WikiClient::new(s.http.clone(), &s.cfg.wiki_url))
}

fn wiki_answer<T: serde::Serialize>(r: Result<T, String>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            eprintln!("rustmad-sync: {e}");
            err(StatusCode::BAD_GATEWAY, "wiki")
        }
    }
}

async fn wiki_pages(State(s): State<Arc<AppState>>) -> Response {
    use crate::wiki::Wiki;
    let Some(w) = own_wiki(&s) else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no wiki");
    };
    wiki_answer(w.list().await)
}

#[derive(Deserialize)]
struct SlugQ {
    #[serde(default)]
    slug: String,
}

async fn wiki_page(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<SlugQ>,
) -> Response {
    use crate::wiki::Wiki;
    if !crate::wiki::valid_slug(&q.slug) {
        return err(StatusCode::BAD_REQUEST, "slug");
    }
    let Some(w) = own_wiki(&s) else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no wiki");
    };
    wiki_answer(w.get(&q.slug).await)
}

/// The merge base this node keeps for its page (JSON `null` when none).
async fn wiki_base(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<SlugQ>,
) -> Response {
    if !crate::wiki::valid_slug(&q.slug) {
        return err(StatusCode::BAD_REQUEST, "slug");
    }
    Json(crate::wiki::read_base(&s.cfg.data_dir, &q.slug)).into_response()
}

async fn wiki_put(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<SlugQ>,
    body: axum::body::Bytes,
) -> Response {
    use crate::wiki::Wiki;
    if !crate::wiki::valid_slug(&q.slug) {
        return err(StatusCode::BAD_REQUEST, "slug");
    }
    let Ok(mut p) = serde_json::from_slice::<crate::wiki::Put>(&body) else {
        return err(StatusCode::BAD_REQUEST, "body");
    };
    if p.title.trim().is_empty() || p.title.len() > 1000 {
        return err(StatusCode::BAD_REQUEST, "title");
    }
    p.identity = p
        .identity
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect();
    let Some(w) = own_wiki(&s) else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "no wiki");
    };
    wiki_answer(w.put(&q.slug, &p).await)
}

#[derive(Deserialize, Default)]
struct RunReq {
    #[serde(default)]
    kinds: Option<Vec<String>>,
}

/// "Sync now" in the UI.
async fn api_run(State(s): State<Arc<AppState>>, body: Option<Json<RunReq>>) -> Response {
    let kinds = body.and_then(|Json(b)| b.kinds);
    match s.runner.start(s.clone(), kinds, true) {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response(),
        Err(_) => err(StatusCode::CONFLICT, "busy"),
    }
}

/// The peer asks this node to pull from it (after its own pull); no ask back.
async fn sync_run(State(s): State<Arc<AppState>>) -> Response {
    match s.runner.start(s.clone(), None, false) {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response(),
        Err(_) => err(StatusCode::CONFLICT, "busy"),
    }
}

/// "Break pair": the peer file goes; data stays on both nodes.
async fn api_forget(State(s): State<Arc<AppState>>) -> Response {
    let _g = s.peer_lock.lock().await;
    match crate::peer::forget(&s.cfg.peer_file) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => {
            eprintln!("rustmad-sync: forget: {e}");
            err(StatusCode::INTERNAL_SERVER_ERROR, "forget")
        }
    }
}

async fn api_check_clear(State(s): State<Arc<AppState>>, Json(b): Json<SlugQ>) -> Response {
    match crate::component::clear_check(&s, &b.slug) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => {
            eprintln!("rustmad-sync: wiki check: {e}");
            err(StatusCode::INTERNAL_SERVER_ERROR, "check")
        }
    }
}
