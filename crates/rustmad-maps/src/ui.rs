//! Maps page: a fragment for the core page, its script and style, and map styles.

use crate::AppState;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use std::collections::BTreeMap;
use std::sync::Arc;

const EN: &str = include_str!("../locales/en.toml");
const RU: &str = include_str!("../locales/ru.toml");
const MAPS_JS: &str = include_str!("../static/maps.js");
const MAPS_CSS: &str = include_str!("../static/maps.css");
const PRINT_JS: &str = include_str!("../static/print.js");
const PRINT_CSS: &str = include_str!("../static/print.css");

/// UI texts for a language (`en` for anything without a catalog).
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
    let lang = s.lang();
    let t = texts(&lang);
    let data = esc(&serde_json::to_string(&t).unwrap_or_default());
    let zooms: String = (crate::selection::MIN_ZOOM..=crate::selection::MAX_ZOOM)
        .map(|z| {
            format!(
                "<option value=\"{z}\"{}>{z}</option>",
                if z == 14 { " selected" } else { "" }
            )
        })
        .collect();
    Html(format!(
        r#"<link rel="stylesheet" href="/c/maps/public/assets/maplibre/maplibre-gl.css">
<link rel="stylesheet" href="/c/maps/static/maps.css">
<section id="maps" data-lang="{lang}" data-texts="{data}">
  <aside class="maps-side">
    <h2>{regions}</h2>
    <button id="maps-refresh" type="button">{refresh}</button>
    <p id="maps-note"></p>
    <div id="maps-tree"></div>
    <label>{zoom} <select id="maps-zoom">{zooms}</select></label>
    <label><input type="checkbox" id="maps-routing"> {routing_layer}</label>
    <p id="maps-estimate"></p>
    <button id="maps-download" type="button">{download}</button>
    <button id="maps-resume" type="button" hidden>{resume}</button>
    <div id="maps-progress"><progress max="100" value="0"></progress> <span></span></div>
    <section id="maps-route-settings">
      <h3>{route}</h3>
      <p class="maps-hint">{route_hint}</p>
      <label>{place_search} <input id="maps-place-search" type="search" autocomplete="off" placeholder="Split, Загреб…"></label>
      <p class="maps-hint">{place_hint}</p>
      <ul id="maps-place-results" class="maps-places"></ul>
      {settings}
      <button id="maps-route-clear" type="button">{route_clear}</button>
      <p id="maps-route-info" aria-live="polite"></p>
      <label><input type="checkbox" id="maps-articles"> {articles}</label>
      <ul id="maps-articles-list" class="maps-articles"></ul>
      <button id="maps-report" type="button">{report_btn}</button>
      <label>{print_scale} <select id="maps-print-scale">
        <option value="50000">1:50 000</option><option value="100000">1:100 000</option>
        <option value="200000" selected>1:200 000</option><option value="500000">1:500 000</option>
      </select></label>
      <button id="maps-print-open" type="button">{print}</button>
      <ul id="maps-report-list" class="maps-report"></ul>
      <h3>{blockages}</h3>
      <p class="maps-hint">{block_hint}</p>
      <label>{block_radius} <select id="maps-block-radius">
        <option value="100">100 m</option><option value="300" selected>300 m</option>
        <option value="1000">1 km</option><option value="3000">3 km</option><option value="5000">5 km</option>
      </select></label>
      <ul id="maps-blockages" class="maps-blockages"></ul>
    </section>
  </aside>
  <div id="map"></div>
</section>
<script type="module" src="/c/maps/static/maps.js"></script>"#,
        lang = esc(&lang),
        routing_layer = esc(&t["routing_layer"]),
        route = esc(&t["route"]),
        route_hint = esc(&t["route_hint"]),
        place_search = esc(&t["place_search"]),
        place_hint = esc(&t["place_hint"]),
        route_clear = esc(&t["route_clear"]),
        report_btn = esc(&t["report_btn"]),
        articles = esc(&t["articles"]),
        print_scale = esc(&t["print_scale"]),
        print = esc(&t["print"]),
        blockages = esc(&t["blockages"]),
        block_hint = esc(&t["block_hint"]),
        block_radius = esc(&t["block_radius"]),
        settings = route_settings(&t),
        regions = esc(&t["regions"]),
        refresh = esc(&t["refresh"]),
        zoom = esc(&t["zoom"]),
        download = esc(&t["download"]),
        resume = esc(&t["resume"]),
    ))
}

/// One select per road kind with the four levels.
fn route_settings(t: &BTreeMap<String, String>) -> String {
    let levels = ["allow", "little", "strong", "forbid"];
    [
        "motorway", "trunk", "primary", "ferry", "tunnel", "bridge", "track", "people",
    ]
    .iter()
    .map(|k| {
        let opts: String = levels
            .iter()
            .map(|l| {
                format!(
                    "<option value=\"{l}\">{}</option>",
                    esc(&t[&format!("level_{l}")])
                )
            })
            .collect();
        format!(
            "<label>{} <select id=\"route-{k}\" data-key=\"{k}\">{opts}</select></label>",
            esc(&t[&format!("set_{k}")])
        )
    })
    .collect::<Vec<_>>()
    .join("\n      ")
}

/// Print view: a standalone document (no core wrapper, so the theme does not disturb
/// printing): route sheet and map pages, filled by `print.js`.
pub async fn print_page(State(s): State<Arc<AppState>>) -> Response {
    let lang = s.lang();
    let t = texts(&lang);
    let data = esc(&serde_json::to_string(&t).unwrap_or_default());
    let body = format!(
        r#"<!doctype html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} — rustmad</title>
<link rel="stylesheet" href="/c/maps/public/assets/maplibre/maplibre-gl.css">
<link rel="stylesheet" href="/c/maps/static/print.css">
</head>
<body>
<section id="maps-print" data-lang="{lang}" data-texts="{data}">
  <div id="print-controls"><button id="print-go" type="button" disabled>{go}</button> <span id="print-status">{loading}</span></div>
  <div id="print-sheet"></div>
  <div id="print-pages"></div>
</section>
<script type="module" src="/c/maps/static/print.js"></script>
</body>
</html>
"#,
        lang = esc(&lang),
        title = esc(&t["print_title"]),
        go = esc(&t["print_go"]),
        loading = esc(&t["print_loading"]),
    );
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response()
}

pub async fn static_file(UrlPath(name): UrlPath<String>) -> Response {
    let (body, ct) = match name.as_str() {
        "maps.js" => (MAPS_JS, "text/javascript; charset=utf-8"),
        "maps.css" => (MAPS_CSS, "text/css; charset=utf-8"),
        "print.js" => (PRINT_JS, "text/javascript; charset=utf-8"),
        "print.css" => (PRINT_CSS, "text/css; charset=utf-8"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, ct)], body).into_response()
}

/// `light` → VersaTiles `colorful`, `dark` → `colorful-dark`; local URLs, labels in `lang`.
pub async fn style(
    State(s): State<Arc<AppState>>,
    UrlPath(name): UrlPath<String>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    let dir = match name.as_str() {
        "light" => "colorful",
        "dark" => "colorful-dark",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let path = s.cfg.dir.join("assets/styles").join(dir).join("en.json");
    let Ok(raw) = tokio::fs::read(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(v) = serde_json::from_slice(&raw) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let lang = q.get("lang").map(String::as_str).unwrap_or("en");
    axum::Json(crate::assets::rewrite_style(v, lang)).into_response()
}
