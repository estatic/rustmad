#![allow(dead_code)]
//! An in-memory sausagewiki: `/_sitemap`, `GET /{slug}?edit`, `PUT /{slug}` (form).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Form, Json, Router};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct Page {
    pub title: String,
    pub body: String,
    pub revision: i32,
}

#[derive(Default)]
pub struct Data {
    pub pages: BTreeMap<String, Page>,
    pub puts: usize,
    pub fail_put: bool,
    pub identities: Vec<String>,
}

pub type Shared = Arc<Mutex<Data>>;

impl Data {
    pub fn set(&mut self, slug: &str, body: &str) {
        let rev = self.pages.get(slug).map_or(1, |p| p.revision + 1);
        self.pages.insert(
            slug.into(),
            Page {
                title: slug.to_uppercase(),
                body: body.into(),
                revision: rev,
            },
        );
    }
    pub fn body(&self, slug: &str) -> String {
        self.pages[slug].body.clone()
    }
    pub fn rev(&self, slug: &str) -> i32 {
        self.pages[slug].revision
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub async fn start() -> (String, Shared) {
    let data: Shared = Arc::new(Mutex::new(Data::default()));
    let app = Router::new()
        .route("/_sitemap", get(sitemap))
        .route("/{slug}", get(page).put(put))
        .with_state(data.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{a}"), data)
}

async fn sitemap(State(d): State<Shared>) -> Html<String> {
    let d = d.lock().unwrap();
    let mut s = String::from("<ul class=\"dense\"\n    ");
    for (slug, p) in &d.pages {
        s.push_str(&format!(
            "><li><a href=\"{}\">{}</a></li\n    ",
            esc(slug),
            esc(&p.title)
        ));
    }
    s.push_str("></ul>");
    Html(format!("<html><body>{s}</body></html>"))
}

async fn page(State(d): State<Shared>, Path(slug): Path<String>) -> Response {
    let d = d.lock().unwrap();
    let Some(p) = d.pages.get(&slug) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Html(format!(
        "<form><h1><input autocomplete=off type=text name=title value=\"{}\" placeholder=\"Title\" required></h1>\n\
         <input autocomplete=off type=hidden name=base_revision value=\"{}\">\n\
         <textarea autocomplete=off name=body placeholder=\"Article goes here\">{}</textarea>\n\
         <textarea autocomplete=off class=\"shadow-control\"></textarea></form>",
        esc(&p.title),
        p.revision,
        esc(&p.body)
    ))
    .into_response()
}

async fn put(
    State(d): State<Shared>,
    Path(slug): Path<String>,
    h: HeaderMap,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    let mut d = d.lock().unwrap();
    if d.fail_put {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    d.puts += 1;
    if let Some(i) = h.get("x-identity").and_then(|v| v.to_str().ok()) {
        d.identities.push(i.to_string());
    }
    let base = &f["base_revision"];
    let cur = d.pages.get(&slug).map(|p| p.revision);
    match (base.as_str(), cur) {
        ("NEW", None) => {}
        ("NEW", Some(_)) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        (b, Some(c)) if b.parse::<i32>().ok() == Some(c) => {}
        (_, Some(c)) => {
            return Json(
                json!({"conflict": true, "slug": slug, "revision": c, "title": "", "body": ""}),
            )
            .into_response()
        }
        (_, None) => return StatusCode::NOT_FOUND.into_response(),
    }
    let rev = cur.unwrap_or(0) + 1;
    d.pages.insert(
        slug.clone(),
        Page {
            title: f["title"].clone(),
            body: f["body"].clone(),
            revision: rev,
        },
    );
    Json(json!({"conflict": false, "slug": slug, "revision": rev, "title": f["title"], "body": f["body"]})).into_response()
}
