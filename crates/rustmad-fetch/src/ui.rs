//! The Downloads page: a fragment for the core page, its script and style.

use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use std::collections::BTreeMap;
use std::sync::Arc;

const EN: &str = include_str!("../locales/en.toml");
const RU: &str = include_str!("../locales/ru.toml");
const JS: &str = include_str!("../static/fetch.js");
const CSS: &str = include_str!("../static/fetch.css");

pub fn texts(lang: &str) -> BTreeMap<String, String> {
    let mut t: BTreeMap<String, String> = toml::from_str(EN).expect("en.toml");
    if lang == "ru" {
        let ru: BTreeMap<String, String> = toml::from_str(RU).expect("ru.toml");
        t.extend(ru);
    }
    t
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
    Html(format!(
        r#"<link rel="stylesheet" href="/c/fetch/static/fetch.css">
<section id="fetch" data-texts="{data}">
  <h2>{title}</h2>
  <p class="fetch-hint">{hint}</p>
  <table id="fetch-queue">
    <thead><tr><th>{label}</th><th>{who}</th><th>{state}</th><th>{progress}</th><th></th></tr></thead>
    <tbody></tbody>
  </table>
</section>
<script type="module" src="/c/fetch/static/fetch.js"></script>"#,
        title = esc(&t["title"]),
        hint = esc(&t["hint"]),
        label = esc(&t["col_label"]),
        who = esc(&t["col_who"]),
        state = esc(&t["col_state"]),
        progress = esc(&t["col_progress"]),
    ))
}

pub async fn static_file(Path(name): Path<String>) -> Response {
    let (body, ct) = match name.as_str() {
        "fetch.js" => (JS, "text/javascript; charset=utf-8"),
        "fetch.css" => (CSS, "text/css; charset=utf-8"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, ct)], body).into_response()
}
