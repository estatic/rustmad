//! Передача `/c/<id>/…` компоненту (спека §8.1).
//!
//! - страницы (`ui.pages`) — фрагмент HTML в каркасе ядра, CSP `script-src 'self'`;
//! - `static`, `public` — публично; `api` — доступ как `/ops/*` (проверка в `http::require_token`);
//! - ядро → компонент: `Bearer <токен компонента>`, cookie пользователя не передаётся;
//! - тайм-ауты: соединение 5 с, ответ (заголовки) 30 с; тело — потоком, без буфера.
//!   Компонент недоступен → 503 «компонент <name> недоступен».

// Ошибки здесь — готовый ответ (`Response`) для обработчика: упаковка в `Box` ничего не даёт.
#![allow(clippy::result_large_err)]

use super::registry::{Entry, Status};
use crate::http::AppState;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use rustmad_component::Manifest;
use serde_json::json;
use std::sync::OnceLock;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// CSP страниц компонента: скрипты только файлами с того же origin.
pub const PAGE_CSP: &str = "script-src 'self'";
/// Заголовки ответа компонента, которые ядро передаёт браузеру.
const PASS_HEADERS: [HeaderName; 5] = [
    header::CONTENT_TYPE,
    header::CONTENT_ENCODING,
    header::CACHE_CONTROL,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
];
/// Заголовки запроса браузера, которые ядро передаёт компоненту.
const FORWARD_HEADERS: [HeaderName; 3] = [header::CONTENT_TYPE, header::ACCEPT, header::RANGE];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/c/{id}", get(slash))
        .route("/c/{id}/", get(page))
        .route("/c/{id}/static/{*p}", get(static_file))
        .route("/c/{id}/public/{*p}", get(public_file))
        .route("/c/{id}/api/{*p}", any(api))
        .route("/c/{id}/events", get(events))
        .route("/c/{id}/{*p}", get(page))
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client")
    })
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn unavailable(name: &str) -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        &format!("@@srv.t035@@ {name} @@srv.t036@@"),
    )
}

async fn slash(Path(id): Path<String>) -> Redirect {
    Redirect::permanent(&format!("/c/{id}/"))
}

/// Запись и манифест компонента. Нет в реестре → 404; нет манифеста или `offline` → 503.
fn target(state: &AppState, id: &str) -> Result<(Entry, Manifest), Response> {
    let entry = state
        .components()
        .and_then(|c| c.registry.get(id))
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "component not found"))?;
    let Some(m) = entry.manifest.clone() else {
        return Err(unavailable(id));
    };
    if entry.status == Status::Offline {
        return Err(unavailable(&m.name));
    }
    Ok((entry, m))
}

/// Остаток пути после `/c/<id>/<skip>` в исходном (не раскодированном) виде, с ведущим `/`.
/// 400, если сегмент после раскодирования — только точки и пробелы (`.`, `..`, `..%20`),
/// содержит `/`, `\`, `;` или управляющий символ, или пуст
/// (`//`; кроме завершающего `/`): иначе ядро и компонент поймут путь по-разному
/// и запрос уйдёт мимо проверки ядра (`static/../api`, `x%2f..%2fapi`).
fn rest(req_path: &str, id: &str, skip: &str) -> Result<String, Response> {
    let prefix = format!("/c/{id}{skip}");
    let r = req_path.strip_prefix(&prefix).unwrap_or("/");
    let r = if r.is_empty() { "/" } else { r };
    let segs: Vec<&str> = r.split('/').skip(1).collect();
    let last = segs.len().saturating_sub(1);
    for (i, seg) in segs.iter().enumerate() {
        let d = percent_encoding::percent_decode_str(seg).decode_utf8_lossy();
        // Только точки и пробелы (`.`, `..`, `.. `, `. .`) — сервер компонента может понять
        // их как `..`. `;` — параметры сегмента (Tomcat/Jetty: `..;` = `..`).
        let dots = !d.is_empty() && d.chars().all(|c| c == '.' || c.is_whitespace());
        if dots
            || d.contains('\\')
            || d.contains('/')
            || d.contains(';')
            || d.chars().any(char::is_control)
            || (d.is_empty() && i != last)
        {
            return Err(error(StatusCode::BAD_REQUEST, "invalid path"));
        }
    }
    Ok(r.to_string())
}

/// Имя сегмента, как его может понять сервер компонента: раскодирован, без параметров
/// после `;`, без конечных `.` и пробелов, в нижнем регистре. По нему ядро решает,
/// ведёт ли путь в `api`/`events` (иначе `api;x`, `api.`, `api%20` обходят проверку).
pub(crate) fn segment_name(seg: &str) -> String {
    let d = percent_encoding::percent_decode_str(seg).decode_utf8_lossy();
    let d = d.split(';').next().unwrap_or("");
    d.trim_end_matches(|c: char| c == '.' || c.is_whitespace() || c.is_control())
        .to_ascii_lowercase()
}

/// Путь у компонента: префикс из манифеста + остаток. Вне `api` путь не должен вести
/// в `/api` компонента (префикс `/` у страниц или static): 400.
fn component_path(prefix: &str, rest: &str, to_api: bool) -> Result<String, Response> {
    let full = format!("{}{}", prefix.trim_end_matches('/'), rest);
    if !to_api {
        let first = full.trim_start_matches('/').split('/').next().unwrap_or("");
        if segment_name(first) == "api" {
            return Err(error(StatusCode::BAD_REQUEST, "invalid path"));
        }
    }
    Ok(full)
}

fn join(base: &str, path: &str, query: Option<&str>) -> String {
    let mut u = format!("{}{}", base.trim_end_matches('/'), path);
    if let Some(q) = query {
        u.push('?');
        u.push_str(q);
    }
    u
}

/// Запрос к компоненту: метод, тело, нужные заголовки, токен компонента.
/// Ждёт заголовки ответа не дольше `RESPONSE_TIMEOUT`.
async fn send(
    entry: &Entry,
    name: &str,
    method: Method,
    url: String,
    headers: &HeaderMap,
    body: Body,
) -> Result<reqwest::Response, Response> {
    let mut rb = client()
        .request(method, url)
        .bearer_auth(&entry.token)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()));
    for h in FORWARD_HEADERS {
        if let Some(v) = headers.get(&h) {
            rb = rb.header(h, v);
        }
    }
    match tokio::time::timeout(RESPONSE_TIMEOUT, rb.send()).await {
        Ok(Ok(r)) => Ok(r),
        Ok(Err(e)) => {
            eprintln!("rustmad-core: component {}: {e}", entry.id);
            Err(unavailable(name))
        }
        Err(_) => {
            eprintln!("rustmad-core: component {}: no response in 30 s", entry.id);
            Err(unavailable(name))
        }
    }
}

fn pass_headers(from: &reqwest::header::HeaderMap) -> HeaderMap {
    let mut h = HeaderMap::new();
    for n in PASS_HEADERS {
        if let Some(v) = from.get(&n) {
            h.insert(n, v.clone());
        }
    }
    h
}

/// Ответ компонента как есть: статус, отобранные заголовки, тело потоком.
/// Ответ идёт с origin ядра: CSP без встроенных скриптов и `nosniff` — всегда.
fn stream(r: reqwest::Response) -> Response {
    let status = r.status();
    let mut headers = pass_headers(r.headers());
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PAGE_CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    (status, headers, Body::from_stream(r.bytes_stream())).into_response()
}

async fn forward(
    state: &AppState,
    id: &str,
    skip: &str,
    prefix: impl FnOnce(&Manifest) -> Option<String>,
    req: Request,
) -> Response {
    let (entry, m) = match target(state, id) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let rest = match rest(req.uri().path(), id, skip) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let Some(prefix) = prefix(&m) else {
        return error(StatusCode::NOT_FOUND, "not provided by the component");
    };
    let path = match component_path(&prefix, &rest, skip == "/api") {
        Ok(p) => p,
        Err(r) => return r,
    };
    let url = join(&entry.base_url, &path, req.uri().query());
    let (parts, body) = req.into_parts();
    match send(&entry, &m.name, parts.method, url, &parts.headers, body).await {
        Ok(r) => stream(r),
        Err(r) => r,
    }
}

async fn static_file(
    State(state): State<AppState>,
    Path((id, _)): Path<(String, String)>,
    req: Request,
) -> Response {
    forward(
        &state,
        &id,
        "/static",
        |m| m.ui.as_ref().map(|u| u.r#static.clone()),
        req,
    )
    .await
}

async fn public_file(
    State(state): State<AppState>,
    Path((id, _)): Path<(String, String)>,
    req: Request,
) -> Response {
    forward(&state, &id, "/public", |m| m.public.clone(), req).await
}

async fn api(
    State(state): State<AppState>,
    Path((id, _)): Path<(String, String)>,
    req: Request,
) -> Response {
    forward(&state, &id, "/api", |_| Some("/api".into()), req).await
}

/// Страница: ответ 200 `text/html` — фрагмент в каркасе ядра; иное — как есть.
async fn page(State(state): State<AppState>, req: Request) -> Response {
    let id = req
        .uri()
        .path()
        .strip_prefix("/c/")
        .and_then(|p| p.split('/').next())
        .unwrap_or("")
        .to_string();
    let (entry, m) = match target(&state, &id) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let rest = match rest(req.uri().path(), &id, "") {
        Ok(r) => r,
        Err(r) => return r,
    };
    // `events` — поток событий (отдельный маршрут), не страница.
    if rest == "/events" || rest.starts_with("/events/") {
        return error(StatusCode::NOT_FOUND, "not found");
    }
    let Some(ui) = m.ui.as_ref() else {
        return error(StatusCode::NOT_FOUND, "component has no pages");
    };
    let path = match component_path(&ui.pages, &rest, false) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let url = join(&entry.base_url, &path, req.uri().query());
    let (parts, _) = req.into_parts();
    let r = match send(
        &entry,
        &m.name,
        Method::GET,
        url,
        &parts.headers,
        Body::empty(),
    )
    .await
    {
        Ok(r) => r,
        Err(r) => return r,
    };
    let is_html = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("text/html"));
    if r.status() != reqwest::StatusCode::OK || !is_html {
        return stream(r);
    }
    let fragment = match tokio::time::timeout(RESPONSE_TIMEOUT, r.bytes()).await {
        Ok(Ok(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => return unavailable(&m.name),
    };
    let html = crate::ui::component_page(
        &crate::ui::component_items(&state),
        &m.name,
        &format!("/c/{id}/"),
        &fragment,
    );
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(PAGE_CSP),
            ),
        ],
        html,
    )
        .into_response()
}

/// `GET /c/<id>/events` — события MQTT компонента `<id>` потоком SSE:
/// `event: <name>`, `data: {"ts", "data"}`. Доступ — как `/ops/*` (`http::require_token`).
/// Отставший получатель пропускает старые события (ёмкость канала — `bus::EVENTS_CAPACITY`).
async fn events(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use tokio::sync::broadcast::error::RecvError;
    let Some(c) = state.components() else {
        return error(StatusCode::NOT_FOUND, "component not found");
    };
    if c.registry.get(&id).is_none() {
        return error(StatusCode::NOT_FOUND, "component not found");
    }
    let rx = c.subscribe_events();
    let stream = futures_util::stream::unfold((rx, id), |(mut rx, id)| async move {
        loop {
            match rx.recv().await {
                Ok((from, name, v)) if from == id => {
                    let ev = Event::default().event(name).data(v.to_string());
                    return Some((Ok::<_, std::convert::Infallible>(ev), (rx, id)));
                }
                Ok(_) | Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
