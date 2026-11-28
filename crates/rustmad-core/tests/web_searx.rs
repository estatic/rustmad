//! Клиент SearXNG: разбор JSON, предел и повторы, язык, таймаут.

use rustmad_core::config::WebCfg;
use rustmad_core::web::searx::{Searx, SearxError};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn cfg(url: &str) -> WebCfg {
    WebCfg {
        searxng_url: url.to_string(),
        ..WebCfg::default()
    }
}

fn result(title: &str, url: &str, content: &str) -> serde_json::Value {
    json!({"title": title, "url": url, "content": content, "engine": "duckduckgo"})
}

#[tokio::test]
async fn searx_parses_results() {
    let srv = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search"))
        .and(query_param("q", "Voron 2.4"))
        .and(query_param("format", "json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [
            result("Voron 2.4 — Build Guide", "https://www.docs.vorondesign.com/build/", "Build guide for the Voron 2.4"),
            result("VoronDesign/Voron-2", "https://github.com/VoronDesign/Voron-2", "CoreXY printer"),
        ]})))
        .mount(&srv)
        .await;
    let r = Searx::new(&cfg(&srv.uri()))
        .search("Voron 2.4")
        .await
        .unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].title, "Voron 2.4 — Build Guide");
    assert_eq!(r[0].url, "https://www.docs.vorondesign.com/build/");
    assert_eq!(r[0].host, "docs.vorondesign.com");
    assert_eq!(r[0].snippet, "Build guide for the Voron 2.4");
    assert_eq!(r[1].host, "github.com");
}

#[tokio::test]
async fn searx_limits_and_dedups() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [
            result("A", "ftp://a.example/x", ""),
            result("B", "https://b.example/", "b"),
            result("B again", "https://b.example/", "b"),
            result("C", "http://c.example/", "c"),
            result("D", "https://d.example/", "d"),
        ]})))
        .mount(&srv)
        .await;
    let c = WebCfg {
        results: 2,
        ..cfg(&srv.uri())
    };
    let r = Searx::new(&c).search("x").await.unwrap();
    let urls: Vec<_> = r.iter().map(|x| x.url.as_str()).collect();
    assert_eq!(urls, ["https://b.example/", "http://c.example/"]);
}

#[tokio::test]
async fn searx_cuts_long_snippet() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [
            result("A", "https://a.example/", &"я".repeat(1000)),
        ]})))
        .mount(&srv)
        .await;
    let r = Searx::new(&cfg(&srv.uri())).search("x").await.unwrap();
    assert!(r[0].snippet.chars().count() <= 300);
}

#[tokio::test]
async fn searx_sends_language_when_set() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .and(query_param("language", "ru"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
        .expect(1)
        .mount(&srv)
        .await;
    let c = WebCfg {
        language: "ru".into(),
        ..cfg(&srv.uri())
    };
    assert!(Searx::new(&c).search("x").await.unwrap().is_empty());
}

#[tokio::test]
async fn searx_timeout_is_error() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"results": []}))
                .set_delay(std::time::Duration::from_millis(500)),
        )
        .mount(&srv)
        .await;
    let c = WebCfg {
        search_timeout_ms: 100,
        ..cfg(&srv.uri())
    };
    let e = Searx::new(&c).search("x").await.unwrap_err();
    assert!(matches!(e, SearxError::Timeout), "{e:?}");
}

#[tokio::test]
async fn searx_http_error_is_error() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&srv)
        .await;
    let e = Searx::new(&cfg(&srv.uri())).search("x").await.unwrap_err();
    assert!(matches!(e, SearxError::Http(_)), "{e:?}");
}

/// Адрес хранится нормализованным: табы и переводы строк (WHATWG их выбрасывает)
/// не попадают в строку «Источник:» файла.
#[tokio::test]
async fn searx_stores_normalized_url() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [
            result("A", "https://a.example/x\n# injected\ty", "a"),
        ]})))
        .mount(&srv)
        .await;
    let r = Searx::new(&cfg(&srv.uri())).search("x").await.unwrap();
    assert_eq!(r.len(), 1);
    assert!(
        !r[0].url.contains('\n') && !r[0].url.contains('\t'),
        "{:?}",
        r[0].url
    );
    assert!(
        r[0].url.starts_with("https://a.example/x"),
        "{:?}",
        r[0].url
    );
}

/// Хост без точки (`http://go/v1/…` — сломанный переход поисковика) — не публичный
/// сайт: такие ссылки отбрасываются.
#[tokio::test]
async fn searx_drops_single_label_hosts() {
    let srv = MockServer::start().await;
    Mock::given(path("/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [
            result("Voron 2.4 - Wikipedia", "http://go/v1/Ae-Ah946dZ", ""),
            result("Voron 2.4 - Wikipedia", "https://en.wikipedia.org/wiki/Voron_2.4", ""),
            result("Local", "http://localhost/x", ""),
        ]})))
        .mount(&srv)
        .await;
    let r = Searx::new(&cfg(&srv.uri())).search("x").await.unwrap();
    let urls: Vec<_> = r.iter().map(|x| x.url.as_str()).collect();
    assert_eq!(urls, ["https://en.wikipedia.org/wiki/Voron_2.4"]);
}
