//! The component page (`/c/mesh/`): status, settings, journal.

use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use std::collections::BTreeMap;
use std::sync::Arc;

const EN: &str = include_str!("../locales/ui.en.toml");
const RU: &str = include_str!("../locales/ui.ru.toml");
const JS: &str = include_str!("../static/mesh.js");
const CSS: &str = include_str!("../static/mesh.css");

pub fn texts(lang: &str) -> BTreeMap<String, String> {
    let raw = if lang == "ru" { RU } else { EN };
    toml::from_str(raw).unwrap_or_default()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub async fn page(State(s): State<Arc<AppState>>) -> Html<String> {
    let t = texts(&s.lang());
    let data = esc(&serde_json::to_string(&t).unwrap_or_default());
    let g = |k: &str| esc(t.get(k).map_or(k, String::as_str));
    Html(format!(
        r#"<link rel="stylesheet" href="/c/mesh/static/mesh.css">
<section id="mesh" data-texts="{data}">
  <h2>{title}</h2>
  <p class="mesh-warn">{warn}</p>
  <h3>{status}</h3>
  <dl id="mesh-status"></dl>
  <h3>{settings}</h3>
  <form id="mesh-settings"></form>
  <h3>{journal}</h3>
  <table id="mesh-journal">
    <thead><tr><th>{time}</th><th>{node}</th><th>{command}</th><th>{outcome}</th><th>{packets}</th></tr></thead>
    <tbody></tbody>
  </table>
</section>
<script type="module" src="/c/mesh/static/mesh.js"></script>"#,
        title = g("title"),
        warn = g("warn_http"),
        status = g("h_status"),
        settings = g("h_settings"),
        journal = g("h_journal"),
        time = g("col_time"),
        node = g("col_node"),
        command = g("col_command"),
        outcome = g("col_outcome"),
        packets = g("col_packets"),
    ))
}

pub async fn static_file(Path(name): Path<String>) -> Response {
    let (body, ct) = match name.as_str() {
        "mesh.js" => (JS, "text/javascript; charset=utf-8"),
        "mesh.css" => (CSS, "text/css; charset=utf-8"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, ct)], body).into_response()
}
