//! Задача 2.1: `GET /library` (список ZIM из каталога Kiwix) и переход к статье.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::library::LibraryService;
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const BOOK: &str = "wikibooks_be_all_nopic_2017-02";

fn catalog() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kiwix_entries.xml"),
    )
    .unwrap()
}

async fn kiwix() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/catalog/v2/entries"))
        .and(query_param("count", "-1"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(catalog(), "application/atom+xml"))
        .mount(&s)
        .await;
    s
}

async fn spawn(library: Option<LibraryService>) -> String {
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
    let mut state = AppState::new(Arc::new(search)).with_lang(rustmad_core::i18n::Lang::Ru);
    if let Some(l) = library {
        state = state.with_library(Arc::new(l));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

/// GET без следования редиректам: (код, Location, тело JSON).
async fn get(url: &str) -> (u16, Option<String>, Value) {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let resp = client.get(url).send().await.unwrap();
    let status = resp.status().as_u16();
    let location = resp
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_string());
    (status, location, resp.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn library_lists_zims() {
    let k = kiwix().await;
    let app = spawn(Some(LibraryService::new(&k.uri()))).await;

    let (status, _, body) = get(&format!("{app}/library")).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({"books": [{
            "id": "e05d7de7-41cd-85d0-c38e-f79cff8f78d6",
            "name": "kiwix.wikibooks_be_all",
            "title": "Wikibooks",
            "summary": "З пляцоўкі Wikibooks",
            "language": "bel",
            "articles": 66,
            "updated": "2017-02-13T00:00:00Z",
            "book": BOOK,
            "url": format!("/library/{BOOK}/")
        }]})
    );
}

#[tokio::test]
async fn library_article_redirects_to_kiwix() {
    let k = kiwix().await;
    let app = spawn(Some(LibraryService::new(&k.uri()))).await;

    let (status, location, _) = get(&format!(
        "{app}/library/{BOOK}/A/%D0%86%D0%BD%D0%B4%D1%8B%D0%B9%D1%81%D0%BA%D0%B0%D1%8F%20%D0%BA%D1%83%D1%85%D0%BD%D1%8F.html"
    ))
    .await;

    assert_eq!(status, 302);
    assert_eq!(
        location.unwrap(),
        format!(
            "{}/content/{BOOK}/A/%D0%86%D0%BD%D0%B4%D1%8B%D0%B9%D1%81%D0%BA%D0%B0%D1%8F%20%D0%BA%D1%83%D1%85%D0%BD%D1%8F.html",
            k.uri()
        )
    );

    let (status, location, _) = get(&format!("{app}/library/{BOOK}/")).await;
    assert_eq!(status, 302);
    assert_eq!(location.unwrap(), format!("{}/content/{BOOK}/", k.uri()));
}

#[tokio::test]
async fn library_rejects_bad_book_or_path() {
    let k = kiwix().await;
    let app = spawn(Some(LibraryService::new(&k.uri()))).await;

    for p in [
        "bad%20book/A/x",
        "..%2F..%2Fetc/x",
        &format!("{BOOK}/A/..%2F..%2Fcatalog/x"),
    ] {
        let (status, location, body) = get(&format!("{app}/library/{p}")).await;
        assert_eq!(status, 400, "{p}: {body}");
        assert_eq!(location, None);
    }
}

/// `reqwest` нормализует `%2E%2E` до отправки, поэтому запрос идёт сырым TCP.
#[tokio::test]
async fn library_rejects_encoded_dot_segments() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let k = kiwix().await;
    let app = spawn(Some(LibraryService::new(&k.uri()))).await;
    let addr = app.strip_prefix("http://").unwrap();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET /library/{BOOK}/A/%2E%2E/x HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).await.unwrap();
    assert!(buf.starts_with("HTTP/1.0 400"), "response: {buf}");
}

#[tokio::test]
async fn library_not_configured_is_503() {
    let app = spawn(None).await;
    let (status, _, body) = get(&format!("{app}/library")).await;
    assert_eq!(status, 503);
    assert_eq!(body, json!({"error": "library (kiwix) is not configured"}));
}

#[tokio::test]
async fn kiwix_down_is_502_without_details() {
    let app = spawn(Some(LibraryService::new("http://127.0.0.1:1"))).await;
    let (status, _, body) = get(&format!("{app}/library")).await;
    assert_eq!(status, 502);
    assert_eq!(body, json!({"error": "library (kiwix) unavailable"}));
}

/// phase-m M2: обход заглушек-перенаправлений — общий для читалки и перевода.
#[tokio::test]
async fn article_following_stubs_returns_target_and_its_path() {
    let kiwix = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/content/{BOOK}/A/Old")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            r#"<html><head><meta http-equiv="refresh" content="0;URL='./New#x'"></head></html>"#,
            "text/html",
        ))
        .mount(&kiwix)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/content/{BOOK}/A/New")))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<p>Target text.</p>", "text/html"))
        .mount(&kiwix)
        .await;
    let lib = LibraryService::new(&kiwix.uri());
    let (html, final_path) = lib.article_following_stubs(BOOK, "A/Old").await.unwrap();
    assert!(html.contains("Target text."), "{html}");
    assert_eq!(final_path, "A/New");
}
