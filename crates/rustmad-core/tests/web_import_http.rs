//! `POST /ops/web/import` и `GET /ops/web/import/{id}`: простой импорт.

use rustmad_core::config::{ProviderCfg, WebCfg};
use rustmad_core::embed::Embedder;
use rustmad_core::files::FileStore;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::web::fetch::Net;
use rustmad_core::web::searx::WebResult;
use rustmad_core::web::Web;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

pub struct App {
    pub url: String,
    pub web: Arc<Web>,
    pub files: Arc<FileStore>,
}

pub async fn spawn(open_ops: bool) -> App {
    let provider = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "llm".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&provider, "nomic-embed-text"),
    );
    let web = Arc::new(Web::new(
        WebCfg {
            searxng_url: "http://searx.invalid".into(),
            ..WebCfg::default()
        },
        &provider,
        Net::AnyForTests,
    ));
    let dir =
        std::env::temp_dir().join(format!("rustmad-webhttp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = Arc::new(FileStore::new(dir.clone(), dir.join("files.json")));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_ops_token(Some("ops".into()))
        .with_open_ops(open_ops)
        .with_files(files.clone())
        .with_web(web.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    App {
        url: format!("http://{addr}"),
        web,
        files,
    }
}

async fn site() -> MockServer {
    let srv = MockServer::start().await;
    for (p, t) in [("/a", "Page A"), ("/b", "Page B"), ("/c", "Page C")] {
        Mock::given(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(
                    "<html><body><article><h1>{t}</h1><p>Text of {t}.</p></article></body></html>"
                ),
                "text/html",
            ))
            .mount(&srv)
            .await;
    }
    srv
}

fn results(base: &str) -> Vec<WebResult> {
    ["/a", "/b", "/c"]
        .iter()
        .map(|p| WebResult {
            title: p.to_string(),
            url: format!("{base}{p}"),
            host: "127.0.0.1".into(),
            snippet: String::new(),
        })
        .collect()
}

async fn post(app: &App, body: Value, auth: bool) -> (u16, Value) {
    let mut r = reqwest::Client::new()
        .post(format!("{}/ops/web/import", app.url))
        .header("host", "localhost")
        .json(&body);
    if auth {
        r = r.bearer_auth("ops");
    }
    let r = r.send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

async fn wait_done(app: &App, id: &str) -> Value {
    for _ in 0..100 {
        let v: Value = reqwest::Client::new()
            .get(format!("{}/ops/web/import/{id}", app.url))
            .bearer_auth("ops")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if v["state"] == "done" {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("import not done");
}

fn web_files(app: &App) -> Vec<String> {
    let mut v: Vec<_> = app
        .files
        .list()
        .unwrap()
        .into_iter()
        .map(|f| f.name)
        .filter(|n| n.starts_with("web-"))
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn import_saves_selected_pages_as_files() {
    let srv = site().await;
    let app = spawn(false).await;
    let set = app.web.sets.insert("q".into(), results(&srv.uri()));
    let (st, b) = post(
        &app,
        json!({"set": set, "items": [0, 2], "merge": false}),
        true,
    )
    .await;
    assert_eq!(st, 202, "{b}");
    let id = b["id"].as_str().unwrap();
    assert_eq!(id.len(), 32);
    let s = wait_done(&app, id).await;
    assert_eq!(s["pages_saved"], 2, "{s}");
    assert_eq!(s["merge"], false);
    assert_eq!(s["errors"], json!([]));
    let names = web_files(&app);
    assert_eq!(names.len(), 2, "{names:?}");
    let a = names.iter().find(|n| n.contains("page-a")).unwrap();
    let text = std::fs::read_to_string(app.files.dir().join(a)).unwrap();
    assert!(text.starts_with("# Page A\n\nИсточник: "), "{text}");
    assert!(text.contains("Text of Page A."), "{text}");
}

#[tokio::test]
async fn import_requires_ops_auth() {
    let app = spawn(false).await;
    let set = app
        .web
        .sets
        .insert("q".into(), results("https://e.example"));
    let (st, _) = post(
        &app,
        json!({"set": set, "items": [0], "merge": false}),
        false,
    )
    .await;
    assert_eq!(st, 401);
}

#[tokio::test]
async fn import_same_url_twice_reports_exists() {
    let srv = site().await;
    let app = spawn(false).await;
    let set = app.web.sets.insert("q".into(), results(&srv.uri()));
    let (_, b) = post(
        &app,
        json!({"set": set, "items": [1], "merge": false}),
        true,
    )
    .await;
    wait_done(&app, b["id"].as_str().unwrap()).await;
    let (_, b) = post(
        &app,
        json!({"set": set, "items": [1], "merge": false}),
        true,
    )
    .await;
    let s = wait_done(&app, b["id"].as_str().unwrap()).await;
    assert_eq!(s["pages_saved"], 0, "{s}");
    assert_eq!(s["errors"][0]["n"], 1);
    assert_eq!(s["errors"][0]["error"], "Страница уже в библиотеке.");
    assert_eq!(web_files(&app).len(), 1);
}

#[tokio::test]
async fn import_page_error_does_not_stop_others() {
    let srv = site().await;
    let app = spawn(false).await;
    let mut r = results(&srv.uri());
    r[0].url = format!("{}/missing", srv.uri());
    let set = app.web.sets.insert("q".into(), r);
    let (_, b) = post(
        &app,
        json!({"set": set, "items": [0, 1], "merge": false}),
        true,
    )
    .await;
    let s = wait_done(&app, b["id"].as_str().unwrap()).await;
    assert_eq!(s["pages_saved"], 1, "{s}");
    assert_eq!(s["errors"][0]["n"], 0);
    assert!(
        s["errors"][0]["error"].as_str().unwrap().contains("404"),
        "{s}"
    );
}

#[tokio::test]
async fn import_unknown_set_is_404() {
    let app = spawn(false).await;
    let (st, b) = post(
        &app,
        json!({"set": "0".repeat(32), "items": [0], "merge": false}),
        true,
    )
    .await;
    assert_eq!(st, 404);
    assert_eq!(
        b["error"],
        "Результаты поиска устарели. Задайте вопрос снова."
    );
}

#[tokio::test]
async fn import_empty_items_is_400() {
    let app = spawn(false).await;
    let set = app
        .web
        .sets
        .insert("q".into(), results("https://e.example"));
    let (st, _) = post(&app, json!({"set": set, "items": [], "merge": false}), true).await;
    assert_eq!(st, 400);
    let (st, _) = post(
        &app,
        json!({"set": set, "items": [7], "merge": false}),
        true,
    )
    .await;
    assert_eq!(st, 400);
}

#[tokio::test]
async fn import_status_unknown_id_is_404() {
    let app = spawn(false).await;
    let r = reqwest::Client::new()
        .get(format!("{}/ops/web/import/{}", app.url, "0".repeat(32)))
        .bearer_auth("ops")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);
}
