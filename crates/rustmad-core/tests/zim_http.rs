//! `/ops/zim/*`: sources, catalog with marks, downloads through fetch, queue, cancel.

use rustmad_component::fetch::{FetchClient, Outbox};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::files::FileStore;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::zim_api::Zim;
use rustmad_core::zim_download::Downloads;
use rustmad_core::zim_sources::Sources;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const OPDS: &str = include_str!("fixtures/kiwix_catalog_download.xml");
const OPS: &str = "ops-secret";

#[derive(Default)]
struct Rec(Mutex<Vec<Value>>);
impl Outbox for Rec {
    fn send(&self, body: Value) -> Result<(), String> {
        self.0.lock().unwrap().push(body);
        Ok(())
    }
}

/// The test catalog: the fixture plus one book too big for any disk.
fn opds() -> String {
    OPDS.replace(
        "</feed>",
        r#"<entry><title>Huge</title><name>huge</name><flavour></flavour><language>eng</language>
<link rel="http://opds-spec.org/acquisition/open-access" type="application/x-zim"
 href="https://download.kiwix.org/zim/x/huge_2026-01.zim" length="1000000000000000000" /></entry></feed>"#,
    )
}

async fn catalog_server() -> String {
    let body = opds();
    let app = axum::Router::new().fallback(move || {
        let b = body.clone();
        async move { b }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}/catalog")
}

struct App {
    url: String,
    rec: Arc<Rec>,
}

async fn spawn(fetch_online: bool) -> App {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rustmad-zimhttp-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
    // Already in the library: the newer Wikipedia RU build is "have".
    std::fs::write(dir.join("library/wikipedia_ru_all_nopic_2026-11.zim"), b"z").unwrap();
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let rec = Arc::new(Rec::default());
    let fetch = FetchClient::new("core", rec.clone());
    fetch.set_online(fetch_online);
    let files = Arc::new(FileStore::new(dir.join("library"), dir.join("files.json")));
    let zim = Zim::new(
        Sources::new(
            dir.join("state"),
            rustmad_core::zim_sources::COLLECTIONS,
            &catalog_server().await,
        ),
        Downloads::new(dir.join("state"), fetch),
    );
    let state = AppState::new(Arc::new(search))
        .with_api_token(Some("secret".into()))
        .with_ops_token(Some(OPS.into()))
        .with_files(files)
        .with_zim(Arc::new(zim));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    App {
        url: format!("http://{addr}"),
        rec,
    }
}

fn c() -> reqwest::Client {
    reqwest::Client::new()
}

async fn get(a: &App, path: &str) -> (u16, Value) {
    let r = c()
        .get(format!("{}{path}", a.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

async fn post(a: &App, path: &str, body: Value) -> (u16, Value) {
    let r = c()
        .post(format!("{}{path}", a.url))
        .bearer_auth(OPS)
        .json(&body)
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

const SO: &str = "ru.stackoverflow.com_mul_all_2026-10.zim";

#[tokio::test]
async fn catalog_needs_auth() {
    let a = spawn(true).await;
    let r = c()
        .get(format!("{}/ops/zim/catalog?source=kiwix", a.url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
}

#[tokio::test]
async fn sources_list_mirrors_and_state() {
    let a = spawn(true).await;
    let (s, v) = get(&a, "/ops/zim/sources").await;
    assert_eq!(s, 200);
    assert_eq!(v["sources"][0]["id"], "kiwix");
    assert!(v["mirrors"].as_array().unwrap().len() >= 2);
    assert_eq!(v["fetch_online"], true);
    assert!(v["free"].as_u64().unwrap() > 0);
    assert!(v["auto_index"].is_boolean());
}

#[tokio::test]
async fn catalog_has_marks() {
    let a = spawn(true).await;
    let (s, v) = get(&a, "/ops/zim/catalog?source=kiwix").await;
    assert_eq!(s, 200, "{v}");
    let e = v["entries"].as_array().unwrap();
    assert_eq!(e.len(), 4);
    let wiki = e.iter().find(|x| x["name"] == "wikipedia_ru_all").unwrap();
    assert_eq!(wiki["mark"], "have");
    assert_eq!(e[0]["mark"], "none");
}

#[tokio::test]
async fn download_rewrites_to_chosen_mirror() {
    let a = spawn(true).await;
    let (s, v) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "mirror": "https://ftp.fau.de/kiwix/", "index_after": true, "files": [SO]}),
    )
    .await;
    assert_eq!(s, 202, "{v}");
    assert_eq!(v["refs"][0], "zim:ru.stackoverflow.com_mul_all_2026-10");
    let url = a.rec.0.lock().unwrap()[0]["url"].clone();
    assert_eq!(
        url,
        "https://ftp.fau.de/kiwix/zim/stack_exchange/ru.stackoverflow.com_mul_all_2026-10.zim"
    );
    let (_, q) = get(&a, "/ops/zim/queue").await;
    assert_eq!(q[0]["state"], "queued");
}

#[tokio::test]
async fn unknown_mirror_is_refused() {
    let a = spawn(true).await;
    let (s, _) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "mirror": "https://evil.example/", "index_after": false, "files": [SO]}),
    )
    .await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn download_without_space_is_409() {
    let a = spawn(true).await;
    let (s, v) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "mirror": "", "index_after": false, "files": ["huge_2026-01.zim"]}),
    )
    .await;
    assert_eq!(s, 409);
    assert!(v["short"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn fetch_offline_is_503() {
    let a = spawn(false).await;
    let (s, _) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "mirror": "", "index_after": false, "files": [SO]}),
    )
    .await;
    assert_eq!(s, 503);
}

#[tokio::test]
async fn cancel_roundtrip() {
    let a = spawn(true).await;
    post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "mirror": "", "index_after": false, "files": [SO]}),
    )
    .await;
    let (s, _) = post(
        &a,
        "/ops/zim/cancel",
        json!({"ref": "zim:ru.stackoverflow.com_mul_all_2026-10"}),
    )
    .await;
    assert_eq!(s, 202);
    let (s, _) = post(&a, "/ops/zim/cancel", json!({"ref": "zim:nope"})).await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn custom_source_roundtrip() {
    let a = spawn(true).await;
    let (s, v) = post(
        &a,
        "/ops/zim/sources",
        json!({"name": "mine", "kind": "dir", "url": "https://h/zim/"}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let (_, l) = get(&a, "/ops/zim/sources").await;
    assert!(l["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["id"] == id));
    let r = c()
        .delete(format!("{}/ops/zim/sources/{id}", a.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 204);
    let (s, _) = post(
        &a,
        "/ops/zim/sources",
        json!({"name": "x", "kind": "dir", "url": "file:///etc"}),
    )
    .await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn download_takes_url_and_size_from_the_catalog() {
    let a = spawn(true).await;
    // A file the catalog does not list: refused, nothing sent.
    let (s, _) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "files": ["evil_2026-01.zim"]}),
    )
    .await;
    assert_eq!(s, 400);
    // A book without a size in the catalog: refused.
    let (s, _) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "files": ["vikidia_ru_all_maxi_2026-09.zim"]}),
    )
    .await;
    assert_eq!(s, 400);
    // An unknown source: refused.
    let (s, _) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "nope", "files": [SO]}),
    )
    .await;
    assert_eq!(s, 400);
    assert!(a.rec.0.lock().unwrap().is_empty());
    let (s, _) = post(
        &a,
        "/ops/zim/download",
        json!({"source": "kiwix", "files": [SO]}),
    )
    .await;
    assert_eq!(s, 202);
    let sent = a.rec.0.lock().unwrap()[0].clone();
    assert_eq!(
        sent["url"],
        "https://lb.download.kiwix.org/zim/stack_exchange/ru.stackoverflow.com_mul_all_2026-10.zim"
    );
    assert_eq!(sent["label"], "Stack Overflow на русском");
}
