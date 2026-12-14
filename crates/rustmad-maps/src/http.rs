//! HTTP of the maps component. Everything except `/health` needs the component token
//! (the core adds it; `/public/*` is open to browsers through the core).

use crate::error::MapsError;
use crate::selection::Selection;
use crate::AppState;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as UrlPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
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
        .route("/api/catalog", get(api_catalog))
        .route("/api/catalog/refresh", post(api_refresh))
        .route("/api/selection", get(api_selection).put(api_select))
        .route("/api/estimate", post(api_estimate))
        .route("/api/download", post(api_download))
        .route("/api/resume", post(api_resume))
        .route("/api/route", post(api_route))
        .route("/api/places", get(api_places))
        .route("/api/sea/check", post(api_sea_check))
        .route("/api/sea/places", get(api_sea_places))
        .route("/api/people", get(api_people))
        .route("/api/route/report", post(api_report))
        .route("/api/route/sheet", post(api_sheet))
        .route("/public/grid", get(public_grid))
        .route("/public/print", get(crate::ui::print_page))
        .route("/api/blockages", get(api_blockages).post(api_block_add))
        .route(
            "/api/blockages/{id}",
            axum::routing::delete(api_block_remove),
        )
        .route("/ui/", get(crate::ui::page))
        .route("/static/{name}", get(crate::ui::static_file))
        .route("/public/style/{name}", get(crate::ui::style))
        .route("/public/tiles/{z}/{x}/{y}", get(tile))
        .route("/public/assets/{*path}", get(asset))
        .with_state(state.clone())
        .merge(crate::mcp::router(state.clone()));
    let app = rustmad_component::auth::require_token(app, token.clone(), "/health");
    // Node sync: its own token opens these two routes only (the component token too).
    let sync = Router::new()
        .route("/api/sync/regions", get(api_sync_regions))
        .route("/api/sync/adopt", post(api_sync_adopt))
        .with_state(state.clone())
        .layer(axum::middleware::from_fn_with_state(
            Arc::new((token, state.cfg.sync_token.clone())),
            sync_auth,
        ));
    sync.merge(app)
}

async fn sync_auth(
    State(t): State<Arc<(String, Option<String>)>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let got = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .as_bytes();
    let eq = |want: &str| {
        want.len() == got.len() && want.bytes().zip(got).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
    };
    if eq(&t.0) || t.1.as_deref().is_some_and(eq) {
        next.run(req).await
    } else {
        (axum::http::StatusCode::UNAUTHORIZED, "unauthorized").into_response()
    }
}

async fn api_state(State(s): State<Arc<AppState>>) -> Json<crate::job::Snapshot> {
    Json(s.jobs.snapshot())
}

async fn api_catalog(State(s): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cat = s.catalog();
    Json(serde_json::json!({
        "regions_total": cat.len(),
        "tree": crate::catalog::tree(&cat),
        "refresh": *s.refresh.read().unwrap(),
    }))
}

async fn api_refresh(State(s): State<Arc<AppState>>) -> Result<StatusCode, MapsError> {
    s.refresh_catalog()?;
    Ok(StatusCode::ACCEPTED)
}

async fn api_selection(State(s): State<Arc<AppState>>) -> Result<Json<Selection>, MapsError> {
    Ok(Json(Selection::load(&s.cfg.dir)?))
}

async fn api_select(
    State(s): State<Arc<AppState>>,
    body: Result<Json<Selection>, JsonRejection>,
) -> Result<Json<crate::Estimate>, MapsError> {
    let Json(sel) = body.map_err(|e| MapsError::Invalid(e.body_text()))?;
    Ok(Json(s.select(&sel)?))
}

async fn api_estimate(
    State(s): State<Arc<AppState>>,
    body: Result<Json<Selection>, JsonRejection>,
) -> Result<Json<crate::Estimate>, MapsError> {
    let Json(sel) = body.map_err(|e| MapsError::Invalid(e.body_text()))?;
    Ok(Json(s.estimate(&sel)?))
}

#[derive(serde::Deserialize)]
struct Confirm {
    #[serde(default)]
    confirm: bool,
}

async fn api_download(
    State(s): State<Arc<AppState>>,
    body: Result<Json<Confirm>, JsonRejection>,
) -> Result<StatusCode, MapsError> {
    let Json(c) = body.map_err(|e| MapsError::Invalid(e.body_text()))?;
    s.download(c.confirm)?;
    Ok(StatusCode::ACCEPTED)
}

async fn api_route(
    State(s): State<Arc<AppState>>,
    body: Result<Json<crate::RouteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return MapsError::Invalid(e.body_text()).into_response(),
    };
    match s.route(req).await {
        Ok(r) => Json(route_json(&r)).into_response(),
        Err(e) => route_error(e),
    }
}

fn sea_error(e: crate::SeaError) -> Response {
    let code = match e {
        crate::SeaError::NotReady => StatusCode::CONFLICT,
        crate::SeaError::Invalid(_) => StatusCode::BAD_REQUEST,
    };
    (code, Json(serde_json::json!({ "error": e.to_string() }))).into_response()
}

async fn api_sea_check(
    State(s): State<Arc<AppState>>,
    body: Result<Json<crate::SeaCheckRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return MapsError::Invalid(e.body_text()).into_response(),
    };
    match s.sea_check(req).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => sea_error(e),
    }
}

#[derive(serde::Deserialize)]
struct SeaPlacesQuery {
    q: Option<String>,
    /// `lon,lat`.
    near: Option<String>,
    kind: Option<crate::sea::SeaKind>,
    limit: Option<usize>,
}

async fn api_sea_places(
    State(s): State<Arc<AppState>>,
    q: Result<axum::extract::Query<SeaPlacesQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Ok(axum::extract::Query(q)) = q else {
        return sea_error(crate::SeaError::Invalid("bad query".into()));
    };
    let near = match q.near.as_deref().map(parse_lonlat) {
        None => None,
        Some(Some(p)) => Some(p),
        Some(None) => return sea_error(crate::SeaError::Invalid("near: give lon,lat".into())),
    };
    match s.sea_places(q.q.as_deref(), near, q.kind, q.limit.unwrap_or(10)) {
        Ok(v) => Json(v).into_response(),
        Err(e) => sea_error(e),
    }
}

/// `"lon,lat"` → `[lon, lat]`.
fn parse_lonlat(v: &str) -> Option<[f64; 2]> {
    let (a, b) = v.split_once(',')?;
    let p = [a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?];
    ((-180.0..=180.0).contains(&p[0]) && (-90.0..=90.0).contains(&p[1])).then_some(p)
}

fn route_error(e: crate::route::RouteError) -> Response {
    use crate::route::RouteError as E;
    let code = match e {
        E::NotReady => StatusCode::SERVICE_UNAVAILABLE,
        E::NoRoute | E::NotConnected | E::Blocked(_) => StatusCode::NOT_FOUND,
        E::NoRoadNear(_)
        | E::TooFewPoints
        | E::TooManyPoints
        | E::TooManyForDetours
        | E::UnknownPlace(_) => StatusCode::BAD_REQUEST,
    };
    let mut body = serde_json::json!({ "error": e.to_string() });
    match e {
        E::NoRoadNear(i) => body["point"] = i.into(),
        E::NotConnected => body["code"] = "not_connected".into(),
        _ => {}
    }
    (code, Json(body)).into_response()
}

fn route_json(r: &crate::route::Route) -> serde_json::Value {
    serde_json::json!({
        "geometry": {"type": "LineString", "coordinates": r.geometry},
        "length_m": r.length_m,
        "time_s": r.time_s,
        "bridges": r.bridges,
        "tunnels": r.tunnels,
        "ferries": r.ferries,
    })
}

async fn api_report(
    State(s): State<Arc<AppState>>,
    body: Result<Json<crate::RouteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return MapsError::Invalid(e.body_text()).into_response(),
    };
    match s.report_and_analysis(req).await {
        Ok((r, a)) => Json(serde_json::json!({
            "route": route_json(&r.route),
            "chokepoints": r.chokepoints,
            "analysis": a,
        }))
        .into_response(),
        Err(e) => route_error(e),
    }
}

/// Print scales offered on the page.
pub const SCALES: [f64; 4] = [50_000.0, 100_000.0, 200_000.0, 500_000.0];

#[derive(serde::Deserialize)]
struct SheetRequest {
    points: Vec<crate::PointArg>,
    #[serde(default)]
    settings: crate::route::Settings,
    #[serde(default = "default_scale")]
    scale: f64,
}

fn default_scale() -> f64 {
    200_000.0
}

async fn api_sheet(
    State(s): State<Arc<AppState>>,
    body: Result<Json<SheetRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return MapsError::Invalid(e.body_text()).into_response(),
    };
    if !SCALES.contains(&req.scale) {
        return MapsError::Invalid("scale must be 50000, 100000, 200000 or 500000".into())
            .into_response();
    }
    let scale = req.scale;
    match s
        .sheet(crate::RouteRequest {
            points: req.points,
            settings: req.settings,
            judge_settings: None,
        })
        .await
    {
        Ok(sh) => {
            let pages = crate::print::pages(&sh.route.geometry, scale);
            Json(serde_json::json!({
                "sheet": {
                    "route": route_json(&sh.route),
                    "legs": sh.legs,
                    "places": sh.places,
                    "chokepoints": sh.chokepoints,
                },
                "pages": pages,
                "scale": scale,
                "grid_step_m": if scale <= 100_000.0 { 1_000 } else { 10_000 },
            }))
            .into_response()
        }
        Err(e) => route_error(e),
    }
}

async fn public_grid(
    axum::extract::Query(q): axum::extract::Query<std::collections::BTreeMap<String, String>>,
) -> Result<Json<serde_json::Value>, MapsError> {
    let bbox: Vec<f64> = q
        .get("bbox")
        .map(|b| b.split(',').filter_map(|x| x.trim().parse().ok()).collect())
        .unwrap_or_default();
    let step: f64 = q.get("step").and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let [w, s, e, n] = bbox[..] else {
        return Err(MapsError::Invalid("bbox=w,s,e,n".into()));
    };
    Ok(Json(crate::print::grid([w, s, e, n], step)?))
}

async fn api_places(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<std::collections::BTreeMap<String, String>>,
) -> Response {
    let query = q.get("q").map(String::as_str).unwrap_or("");
    let limit = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(10);
    match s.find_place(query, limit) {
        Ok(h) => Json(h).into_response(),
        Err(e) => route_error(e),
    }
}

/// Most zones in one `/api/people` answer.
const PEOPLE_LIMIT: usize = 5000;

/// `bbox=w,s,e,n`: four finite numbers, w < e, s < n, inside lon/lat ranges.
fn parse_bbox(q: Option<&String>) -> Option<[f64; 4]> {
    let v: Vec<f64> = q?
        .split(',')
        .map(|x| x.trim().parse::<f64>().ok().filter(|f| f.is_finite()))
        .collect::<Option<_>>()?;
    let [w, s, e, n] = v[..] else { return None };
    let lon = -180.0..=180.0;
    let lat = -90.0..=90.0;
    (w < e && s < n && lon.contains(&w) && lon.contains(&e) && lat.contains(&s) && lat.contains(&n))
        .then_some([w, s, e, n])
}

async fn api_people(
    State(s): State<Arc<AppState>>,
    axum::extract::Query(q): axum::extract::Query<std::collections::BTreeMap<String, String>>,
) -> Response {
    let Some(r) = s.router() else {
        return route_error(crate::route::RouteError::NotReady);
    };
    let Some(bbox) = parse_bbox(q.get("bbox")) else {
        return MapsError::Invalid("bbox=w,s,e,n (w < e, s < n)".into()).into_response();
    };
    match tokio::task::spawn_blocking(move || r.people_in(bbox, PEOPLE_LIMIT)).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn api_blockages(State(s): State<Arc<AppState>>) -> Json<Vec<crate::blockages::Blockage>> {
    Json(s.blockages())
}

#[derive(serde::Deserialize)]
struct NewBlockage {
    lat: f64,
    lon: f64,
    radius_m: u32,
    #[serde(default)]
    label: String,
}

async fn api_block_add(
    State(s): State<Arc<AppState>>,
    body: Result<Json<NewBlockage>, JsonRejection>,
) -> Result<(StatusCode, Json<crate::blockages::Blockage>), MapsError> {
    let Json(n) = body.map_err(|e| MapsError::Invalid(e.body_text()))?;
    let b = s.add_blockage(crate::blockages::Blockage {
        id: String::new(),
        lat: n.lat,
        lon: n.lon,
        radius_m: n.radius_m,
        label: n.label,
    })?;
    Ok((StatusCode::CREATED, Json(b)))
}

async fn api_block_remove(
    State(s): State<Arc<AppState>>,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, MapsError> {
    Ok(if s.remove_blockage(&id)? {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    })
}

async fn api_resume(State(s): State<Arc<AppState>>) -> Result<StatusCode, MapsError> {
    s.jobs.resume()?;
    Ok(StatusCode::ACCEPTED)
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
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

async fn api_sync_regions(State(s): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(s.sync_regions())
}

async fn api_sync_adopt(
    State(s): State<Arc<AppState>>,
    body: Result<Json<crate::SyncAdopt>, JsonRejection>,
) -> Result<Json<serde_json::Value>, MapsError> {
    let Json(req) = body.map_err(|e| MapsError::Invalid(e.body_text()))?;
    s.sync_adopt(&req)?;
    Ok(Json(serde_json::json!({"ok": true})))
}
