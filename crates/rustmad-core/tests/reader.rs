//! Задача B.1: `GET /reader?book=&path=` — чистая статья из Kiwix фрагментом HTML.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::library::LibraryService;
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const BOOK: &str = "wikipedia_ru_physics_nopic_2026-10";

/// «Электрический_ток», закодированный по сегменту.
const TOK_ENC: &str = "%D0%AD%D0%BB%D0%B5%D0%BA%D1%82%D1%80%D0%B8%D1%87%D0%B5%D1%81%D0%BA%D0%B8%D0%B9_%D1%82%D0%BE%D0%BA";

const ARTICLE: &str = r#"<!DOCTYPE html><html><head><title>Электрический ток</title>
<script>alert(1)</script><style>p{}</style></head><body>
<h1>Электрический ток</h1>
<table class="infobox"><tr><td>Размерность</td><td>I</td></tr></table>
<p>Электрический ток — направленное движение заряженных частиц.<sup class="reference">[1]</sup></p>
<p>Опасный &lt;b&gt;текст&lt;/b&gt; &amp; символы.</p>
<h2>История<span class="mw-editsection">править</span></h2>
<p>Первые опыты провёл Гальвани.</p>
<div class="navbox">Навигация по разделу</div>
</body></html>"#;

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
    // Токен задан: читалка обязана быть публичной (как библиотека).
    let mut state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()));
    if let Some(l) = library {
        state = state.with_library(Arc::new(l));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://127.0.0.1:{}", addr.port())
}

async fn get(url: &str) -> (u16, String, String) {
    let r = reqwest::get(url).await.unwrap();
    let status = r.status().as_u16();
    let ct = r
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    (status, ct, r.text().await.unwrap())
}

#[tokio::test]
async fn reader_returns_clean_fragment() {
    let kiwix = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/content/{BOOK}/A/{TOK_ENC}")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(ARTICLE, "text/html; charset=utf-8"))
        .expect(1)
        .mount(&kiwix)
        .await;
    let app = spawn(Some(LibraryService::new(&kiwix.uri()))).await;

    let (status, ct, body) = get(&format!(
        "{app}/reader?book={BOOK}&path=A/%D0%AD%D0%BB%D0%B5%D0%BA%D1%82%D1%80%D0%B8%D1%87%D0%B5%D1%81%D0%BA%D0%B8%D0%B9_%D1%82%D0%BE%D0%BA"
    ))
    .await;

    assert_eq!(status, 200, "{body}");
    assert!(ct.starts_with("text/html"), "{ct}");
    assert!(body.contains("<h1>Электрический ток</h1>"), "{body}");
    assert_eq!(body.matches("<h1>").count(), 1, "title once: {body}");
    assert!(body.contains("<h2>История</h2>"), "{body}");
    assert!(
        body.contains("<p>Электрический ток — направленное движение заряженных частиц.</p>"),
        "{body}"
    );
    assert!(
        body.contains("<p>Первые опыты провёл Гальвани.</p>"),
        "{body}"
    );
    for cruft in ["Размерность", "[1]", "править", "Навигация", "alert", "p{}"]
    {
        assert!(!body.contains(cruft), "cruft {cruft:?} leaked: {body}");
    }
    assert!(
        body.contains("Опасный &lt;b&gt;текст&lt;/b&gt; &amp; символы."),
        "text is escaped: {body}"
    );
    assert!(!body.contains("<b>"), "{body}");
    assert!(
        body.contains(&format!(
            "href=\"/library/{BOOK}/A/%D0%AD%D0%BB%D0%B5%D0%BA%D1%82%D1%80%D0%B8%D1%87%D0%B5%D1%81%D0%BA%D0%B8%D0%B9_%D1%82%D0%BE%D0%BA\""
        )),
        "link to original: {body}"
    );
}

#[tokio::test]
async fn reader_rejects_path_traversal() {
    let kiwix = MockServer::start().await;
    let app = spawn(Some(LibraryService::new(&kiwix.uri()))).await;

    for q in [
        format!("book={BOOK}&path=A/../../etc/passwd"),
        format!("book={BOOK}&path=A/%2E%2E/x"),
        "book=..&path=A/x".to_string(),
        "book=a/b&path=A/x".to_string(),
        format!("book={BOOK}"),
        "path=A/x".to_string(),
    ] {
        let (status, _, body) = get(&format!("{app}/reader?{q}")).await;
        assert_eq!(status, 400, "{q}: {body}");
    }
    assert!(kiwix.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn reader_502_when_source_down() {
    let app = spawn(Some(LibraryService::new("http://127.0.0.1:1"))).await;
    let (status, _, body) = get(&format!("{app}/reader?book={BOOK}&path=A/x")).await;
    assert_eq!(status, 502, "{body}");
    assert!(body.contains("library (kiwix) unavailable"), "{body}");
}

#[tokio::test]
async fn reader_404_when_article_missing() {
    let kiwix = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
        .mount(&kiwix)
        .await;
    let app = spawn(Some(LibraryService::new(&kiwix.uri()))).await;
    let (status, _, body) = get(&format!("{app}/reader?book={BOOK}&path=A/Nope")).await;
    assert_eq!(status, 404, "{body}");
}

#[tokio::test]
async fn reader_503_when_library_not_configured() {
    let app = spawn(None).await;
    let (status, _, body) = get(&format!("{app}/reader?book={BOOK}&path=A/x")).await;
    assert_eq!(status, 503, "{body}");
}

// ── Вики (Sausagewiki) ──

use rustmad_core::wiki::WikiReader;

const WIKI_PAGE: &str = r#"<!DOCTYPE html><html><head><title>Rustmad test</title></head>
<body><div class="search-container"><form class="search"><input name=q placeholder=Search></form></div>
<div class="container"><div class="rendered"><div class="hero"><header><h1>Rustmad test</h1></header></div>
<article><p>Вторая &lt;i&gt;версия&lt;/i&gt;.</p><h2>Раздел</h2><ul><li>пункт</li></ul></article></div>
<form id="article-editor" method="POST"><textarea name="body">RAW MARKDOWN SOURCE</textarea>
<button>Save</button></form></div><footer>Sausagewiki footer</footer></body></html>"#;

async fn spawn_wiki(wiki: Option<WikiReader>) -> String {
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
    let mut state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()));
    if let Some(w) = wiki {
        state = state.with_wiki_reader(Arc::new(w));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://127.0.0.1:{}", addr.port())
}

#[tokio::test]
async fn reader_wiki_returns_rendered_article_only() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rustmad-test"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(WIKI_PAGE, "text/html;charset=utf-8"))
        .expect(1)
        .mount(&w)
        .await;
    let app = spawn_wiki(Some(WikiReader::new(&w.uri()))).await;

    let (status, ct, body) = get(&format!("{app}/reader/wiki?page=rustmad-test")).await;

    assert_eq!(status, 200, "{body}");
    assert!(ct.starts_with("text/html"), "{ct}");
    assert!(body.contains("<h1>Rustmad test</h1>"), "{body}");
    assert_eq!(body.matches("<h1>").count(), 1, "{body}");
    assert!(
        body.contains("<p>Вторая &lt;i&gt;версия&lt;/i&gt;.</p>"),
        "{body}"
    );
    assert!(body.contains("<h2>Раздел</h2>"), "{body}");
    assert!(body.contains("<p>пункт</p>"), "{body}");
    for leak in ["RAW MARKDOWN", "Search", "Save", "footer"] {
        assert!(!body.contains(leak), "{leak:?} leaked: {body}");
    }
    assert!(body.contains("href=\"/wiki/rustmad-test\""), "{body}");
}

#[tokio::test]
async fn reader_wiki_rejects_bad_slugs() {
    let w = MockServer::start().await;
    let app = spawn_wiki(Some(WikiReader::new(&w.uri()))).await;
    for q in [
        "page=_new",
        "page=_sitemap",
        "page=a/b",
        "page=a%2Fb",
        "page=..",
        "page=.",
        "page=",
        "",
        "page=a%5Cb",
        "page=a%3Fx",
    ] {
        let (status, _, body) = get(&format!("{app}/reader/wiki?{q}")).await;
        assert_eq!(status, 400, "{q}: {body}");
    }
    assert!(w.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn reader_wiki_errors() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404).set_body_string("no such page"))
        .mount(&w)
        .await;
    let app = spawn_wiki(Some(WikiReader::new(&w.uri()))).await;
    let (status, _, body) = get(&format!("{app}/reader/wiki?page=missing")).await;
    assert_eq!(status, 404, "{body}");

    let app = spawn_wiki(Some(WikiReader::new("http://127.0.0.1:1"))).await;
    let (status, _, body) = get(&format!("{app}/reader/wiki?page=x")).await;
    assert_eq!(status, 502, "{body}");
    assert!(body.contains("wiki (sausagewiki) unavailable"), "{body}");

    let app = spawn_wiki(None).await;
    let (status, _, body) = get(&format!("{app}/reader/wiki?page=x")).await;
    assert_eq!(status, 503, "{body}");
}

/// Заглушка-перенаправление: читалка показывает целевую статью, оригинал — тоже цель.
#[tokio::test]
async fn reader_follows_meta_refresh_stub_to_target() {
    // «Ракетно-ядерный_удар» → «Ядерная_война».
    let stub_enc = "%D0%A0%D0%B0%D0%BA%D0%B5%D1%82%D0%BD%D0%BE-%D1%8F%D0%B4%D0%B5%D1%80%D0%BD%D1%8B%D0%B9_%D1%83%D0%B4%D0%B0%D1%80";
    let target_enc = "%D0%AF%D0%B4%D0%B5%D1%80%D0%BD%D0%B0%D1%8F_%D0%B2%D0%BE%D0%B9%D0%BD%D0%B0";
    let stub = r#"<html><head><title>Ракетно-ядерный удар</title>
<meta http-equiv="refresh" content="0;URL='./Ядерная_война#Раздел'" /></head>
<body><a href="./Ядерная_война#Раздел">Ракетно-ядерный удар</a></body></html>"#;
    let target =
        "<html><head><title>Ядерная война</title></head><body><p>Текст о войне.</p></body></html>";
    let kiwix = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/content/{BOOK}/{stub_enc}")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(stub, "text/html; charset=utf-8"))
        .mount(&kiwix)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/content/{BOOK}/{target_enc}")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(target, "text/html; charset=utf-8"))
        .mount(&kiwix)
        .await;
    let app = spawn(Some(LibraryService::new(&kiwix.uri()))).await;

    let (status, _, body) = get(&format!("{app}/reader?book={BOOK}&path={stub_enc}")).await;

    assert_eq!(status, 200, "{body}");
    assert!(body.contains("<h1>Ядерная война</h1>"), "{body}");
    assert!(body.contains("Текст о войне."), "{body}");
    assert!(
        body.contains(&format!("href=\"/library/{BOOK}/{target_enc}\"")),
        "original points to target: {body}"
    );
}

/// Цикл заглушек не зацикливает читалку.
#[tokio::test]
async fn reader_stops_on_redirect_loop() {
    let loop_html = r#"<meta http-equiv="refresh" content="0;URL='./A_loop'">"#;
    let kiwix = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/content/{BOOK}/A_loop")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(loop_html, "text/html"))
        .mount(&kiwix)
        .await;
    let app = spawn(Some(LibraryService::new(&kiwix.uri()))).await;
    let (status, _, body) = get(&format!("{app}/reader?book={BOOK}&path=A_loop")).await;
    assert_eq!(status, 200, "{body}");
    assert!(kiwix.received_requests().await.unwrap().len() <= 4);
}
