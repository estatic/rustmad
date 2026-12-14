//! The component side: manifest (contract v1), the "Sync" page and its static files.

use crate::AppState;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use rustmad_component::{Manifest, MenuItem, UiPaths, CONTRACT};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const ID: &str = "sync";

pub fn manifest(base_url: &str) -> Manifest {
    Manifest {
        contract: CONTRACT,
        id: ID.into(),
        name: "Sync".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        base_url: base_url.into(),
        health: "/health".into(),
        menu: vec![MenuItem {
            label: "Sync".into(),
            path: "/".into(),
            key: None,
            order: 90,
        }],
        ui: Some(UiPaths {
            pages: "/ui".into(),
            r#static: "/static".into(),
        }),
        mcp: None,
        events: vec![],
        public: None,
    }
}

const EN: &[(&str, &str)] = &[
    ("title", "Sync"),
    ("peer", "Paired node"),
    ("no_peer", "No paired node."),
    ("last_run", "Last run"),
    ("next_run", "Next run"),
    ("never", "never"),
    ("on_request", "only on request"),
    ("now", "Sync now"),
    ("forget", "Break pair"),
    (
        "forget_confirm",
        "Break the pair with this node? Data stays on both nodes.",
    ),
    ("allow", "Allow a new node"),
    ("code_hint", "Type this code on the new node. It works for"),
    ("check", "Pages to check"),
    (
        "check_hint",
        "Both versions are kept on these wiki pages. Edit each page, then mark it done.",
    ),
    ("done", "Done"),
    ("running", "Running"),
    ("failed", "Failed"),
    ("busy", "A run is busy."),
];

const RU: &[(&str, &str)] = &[
    ("title", "Синхронизация"),
    ("peer", "Связанная нода"),
    ("no_peer", "Связанной ноды нет."),
    ("last_run", "Последний запуск"),
    ("next_run", "Следующий запуск"),
    ("never", "не было"),
    ("on_request", "только по запросу"),
    ("now", "Синхронизировать"),
    ("forget", "Разорвать связь"),
    (
        "forget_confirm",
        "Разорвать связь с этой нодой? Данные останутся на обеих нодах.",
    ),
    ("allow", "Разрешить новую ноду"),
    ("code_hint", "Введите этот код на новой ноде. Код действует"),
    ("check", "Страницы для проверки"),
    (
        "check_hint",
        "На этих страницах вики сохранены обе версии. Исправьте страницу и отметьте её.",
    ),
    ("done", "Готово"),
    ("running", "Идёт"),
    ("failed", "Ошибка"),
    ("busy", "Запуск уже идёт."),
];

pub fn texts(lang: &str) -> BTreeMap<&'static str, &'static str> {
    let mut t: BTreeMap<_, _> = EN.iter().copied().collect();
    if lang == "ru" {
        t.extend(RU.iter().copied());
    }
    t
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
}

const PAGE: &str = r#"<section id="sync" data-lang="{lang}" data-texts="{data}">
  <link rel="stylesheet" href="/c/sync/static/sync.css">
  <h1>@title@</h1>
  <div id="sync-peer" aria-live="polite"></div>
  <div id="sync-progress" aria-live="polite"></div>
  <p>
    <button id="sync-now" type="button">@now@</button>
    <button id="sync-allow" type="button">@allow@</button>
    <button id="sync-forget" type="button" class="sync-danger">@forget@</button>
  </p>
  <p id="sync-code" hidden></p>
  <section id="sync-check" hidden>
    <h2>@check@</h2>
    <p class="sync-hint">@check_hint@</p>
    <ul></ul>
  </section>
  <script src="/c/sync/static/sync.js" defer></script>
</section>
"#;

/// The page fragment; the core places it in its layout. `?lang=ru` for Russian.
pub async fn page(
    axum::extract::Query(q): axum::extract::Query<BTreeMap<String, String>>,
) -> Html<String> {
    let lang = q.get("lang").map(String::as_str).unwrap_or("en");
    let lang = if lang == "ru" { "ru" } else { "en" };
    let t = texts(lang);
    let mut html = PAGE.to_string();
    for (k, v) in &t {
        html = html.replace(&format!("@{k}@"), &esc(v));
    }
    let data = esc(&serde_json::to_string(&t).unwrap_or_default());
    Html(html.replace("{lang}", lang).replace("{data}", &data))
}

const JS: &str = include_str!("../static/sync.js");
const CSS: &str = include_str!("../static/sync.css");

pub async fn static_file(Path(name): Path<String>) -> Response {
    let (body, ctype) = match name.as_str() {
        "sync.js" => (JS, "text/javascript; charset=utf-8"),
        "sync.css" => (CSS, "text/css; charset=utf-8"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, ctype)], body).into_response()
}

/// Seconds until the next scheduled run (None: schedule off or no peer).
pub fn next_run(s: &AppState) -> Option<u64> {
    if s.cfg.schedule_mins == 0 || crate::peer::load(&s.cfg.peer_file).is_none() {
        return None;
    }
    let every = s.cfg.schedule_mins * 60;
    let last = s
        .runner
        .progress()
        .last_run
        .unwrap_or_else(crate::peer::now_secs);
    Some((last + every).saturating_sub(crate::peer::now_secs()))
}

pub fn wiki_check(s: &AppState) -> Vec<crate::wiki::Check> {
    std::fs::read(s.cfg.data_dir.join("wiki-check.json"))
        .ok()
        .and_then(|r| serde_json::from_slice(&r).ok())
        .unwrap_or_default()
}

/// Drops one slug from `wiki-check.json`.
pub fn clear_check(s: &AppState, slug: &str) -> Result<(), String> {
    let path = s.cfg.data_dir.join("wiki-check.json");
    let list: Vec<_> = wiki_check(s)
        .into_iter()
        .filter(|c| c.slug != slug)
        .collect();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?,
    )
    .and_then(|_| std::fs::rename(&tmp, &path))
    .map_err(|e| e.to_string())
}

pub type Shared = State<Arc<AppState>>;
