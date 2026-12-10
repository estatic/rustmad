//! `/ops/zim/*` — API панели «Добавить книги» вкладки «Библиотека». Доступ как у
//! остальных `/ops/*` (токен операций или сеанс UI). Спека §4.

use crate::http::AppState;
use crate::zim_catalog::mirror_url;
use crate::zim_download::{Downloads, Pick, PlanError};
use crate::zim_sources::{mark, SourceKind, Sources, MIRRORS};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Источники и загрузки ZIM.
pub struct Zim {
    pub sources: Sources,
    pub downloads: Arc<Downloads>,
}

impl Zim {
    pub fn new(sources: Sources, downloads: Arc<Downloads>) -> Self {
        Zim { sources, downloads }
    }
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn parts(state: &AppState) -> Option<(&Arc<Zim>, &Arc<crate::files::FileStore>)> {
    Some((state.zim()?, state.files()?))
}

fn unconfigured() -> Response {
    err(
        StatusCode::SERVICE_UNAVAILABLE,
        "zim downloads are not configured",
    )
}

/// Имена файлов библиотеки.
fn library(files: &crate::files::FileStore) -> Vec<String> {
    files
        .list()
        .map(|l| l.into_iter().map(|f| f.name).collect())
        .unwrap_or_default()
}

fn free(files: &crate::files::FileStore) -> u64 {
    fs4::available_space(files.dir()).unwrap_or(0)
}

/// `GET /ops/zim/sources`.
pub async fn sources(State(state): State<AppState>) -> Response {
    let Some((z, files)) = parts(&state) else {
        return unconfigured();
    };
    Json(json!({
        "sources": z.sources.list(),
        "mirrors": MIRRORS,
        "fetch_online": z.downloads.fetch_online(),
        "auto_index": crate::autoindex::enabled(&state),
        "free": free(files),
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct NewSource {
    name: String,
    kind: SourceKind,
    url: String,
}

/// `POST /ops/zim/sources`.
pub async fn add_source(State(state): State<AppState>, Json(b): Json<NewSource>) -> Response {
    let Some((z, _)) = parts(&state) else {
        return unconfigured();
    };
    match z.sources.add(&b.name, b.kind, &b.url) {
        Ok(s) => (StatusCode::CREATED, Json(s)).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

/// `DELETE /ops/zim/sources/{id}`.
pub async fn remove_source(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let Some((z, _)) = parts(&state) else {
        return unconfigured();
    };
    match z.sources.remove(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, &e),
    }
}

#[derive(Deserialize)]
pub struct CatalogQuery {
    source: String,
    #[serde(default)]
    refresh: Option<String>,
}

/// `GET /ops/zim/catalog?source=<id>&refresh=1` — список источника с отметками.
pub async fn catalog(State(state): State<AppState>, Query(q): Query<CatalogQuery>) -> Response {
    let Some((z, files)) = parts(&state) else {
        return unconfigured();
    };
    let refresh = matches!(q.refresh.as_deref(), Some("1" | "true"));
    let v = z
        .sources
        .catalog(&q.source, refresh, crate::jobs::unix_now())
        .await;
    let have = library(files);
    let entries: Vec<Value> = v
        .entries
        .iter()
        .map(|e| {
            let mut o = serde_json::to_value(e).unwrap_or(Value::Null);
            o["mark"] = serde_json::to_value(mark(e, &have)).unwrap_or(Value::Null);
            o
        })
        .collect();
    Json(json!({
        "entries": entries,
        "groups": v.groups,
        "fetched_at": v.fetched_at,
        "error": v.error,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct DownloadReq {
    source: String,
    #[serde(default)]
    mirror: String,
    #[serde(default)]
    index_after: bool,
    files: Vec<String>,
}

/// `POST /ops/zim/download` — поставить выбранные книги в очередь. Адрес, размер и
/// название берутся из каталога источника (кэш), а не из запроса: скачать можно только
/// книгу известного каталога.
pub async fn download(State(state): State<AppState>, Json(b): Json<DownloadReq>) -> Response {
    let Some((z, files)) = parts(&state) else {
        return unconfigured();
    };
    if !b.mirror.is_empty() && !MIRRORS.contains(&b.mirror.as_str()) {
        return err(StatusCode::BAD_REQUEST, "unknown mirror");
    }
    if b.files.is_empty() || b.files.len() > 500 {
        return err(StatusCode::BAD_REQUEST, "files: 1–500 names");
    }
    let view = z
        .sources
        .catalog(&b.source, false, crate::jobs::unix_now())
        .await;
    let mut picks = Vec::new();
    for f in &b.files {
        let Some(e) = view.entries.iter().find(|e| &e.file == f) else {
            return err(StatusCode::BAD_REQUEST, &format!("not in the catalog: {f}"));
        };
        let (Some(url), Some(size)) = (e.url.as_deref(), e.size) else {
            return err(StatusCode::BAD_REQUEST, &format!("no address or size: {f}"));
        };
        let url = if b.mirror.is_empty() {
            url.to_string()
        } else {
            mirror_url(url, &b.mirror)
        };
        let title = if e.title.is_empty() {
            &e.file
        } else {
            &e.title
        };
        picks.push(Pick {
            url,
            file: e.file.clone(),
            size,
            title: title.clone(),
        });
    }
    match z
        .downloads
        .start(picks, b.index_after, &library(files), free(files))
    {
        Ok(refs) => (StatusCode::ACCEPTED, Json(json!({ "refs": refs }))).into_response(),
        Err(PlanError::NoSpace { short }) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "not enough space", "short": short })),
        )
            .into_response(),
        Err(PlanError::FetchOffline) => err(
            StatusCode::SERVICE_UNAVAILABLE,
            "the download queue is offline",
        ),
        Err(e @ PlanError::BadFile(_)) => err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

/// `GET /ops/zim/queue`.
pub async fn queue(State(state): State<AppState>) -> Response {
    let Some((z, files)) = parts(&state) else {
        return unconfigured();
    };
    z.downloads.poll(files);
    Json(z.downloads.queue()).into_response()
}

#[derive(Deserialize)]
pub struct CancelReq {
    r#ref: String,
}

/// `POST /ops/zim/cancel`.
pub async fn cancel(State(state): State<AppState>, Json(b): Json<CancelReq>) -> Response {
    let Some((z, _)) = parts(&state) else {
        return unconfigured();
    };
    match z.downloads.cancel(&b.r#ref) {
        Ok(()) => StatusCode::ACCEPTED.into_response(),
        Err(e) if e.starts_with("no download") => err(StatusCode::NOT_FOUND, &e),
        Err(e) => err(StatusCode::CONFLICT, &e),
    }
}
