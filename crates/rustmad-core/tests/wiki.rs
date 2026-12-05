//! Задача 2.2: прокси `/wiki/*` → Sausagewiki.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::wiki::WikiProxy;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{body_string, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn spawn(wiki: Option<WikiProxy>, token: Option<&str>) -> String {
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
        .with_api_token(token.map(str::to_string));
    if let Some(w) = wiki {
        state = state.with_wiki(Arc::new(w));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn wiki_read_write_proxied() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Hello"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("<h1>Hello</h1>", "text/html;charset=utf-8"),
        )
        .expect(1)
        .mount(&w)
        .await;
    Mock::given(method("PUT"))
        .and(path("/Hello"))
        .and(header("content-type", "application/x-www-form-urlencoded"))
        .and(body_string("base_revision=1&title=Hello&body=Hi+there"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"conflict": false, "slug": "Hello", "revision": 2})),
        )
        .expect(1)
        .mount(&w)
        .await;
    let app = spawn(Some(WikiProxy::new(&w.uri())), None).await;

    let resp = client()
        .get(format!("{app}/wiki/Hello"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "text/html;charset=utf-8");
    assert_eq!(resp.text().await.unwrap(), "<h1>Hello</h1>");

    let resp = client()
        .put(format!("{app}/wiki/Hello"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("base_revision=1&title=Hello&body=Hi+there")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["revision"], 2);
}

#[tokio::test]
async fn query_root_and_redirects_pass_through() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_search"))
        .and(query_param("q", "ёж"))
        .respond_with(ResponseTemplate::new(200).set_body_string("found"))
        .mount(&w)
        .await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string("front"))
        .mount(&w)
        .await;
    Mock::given(method("POST"))
        .and(path("/_new"))
        .respond_with(ResponseTemplate::new(303).insert_header("location", "Fresh"))
        .mount(&w)
        .await;
    let app = spawn(Some(WikiProxy::new(&w.uri())), None).await;

    let r = client()
        .get(format!("{app}/wiki/_search?q=%D1%91%D0%B6"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.text().await.unwrap(), "found");
    let r = client().get(format!("{app}/wiki/")).send().await.unwrap();
    assert_eq!(r.text().await.unwrap(), "front");
    let r = client()
        .post(format!("{app}/wiki/_new"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("base_revision=NEW&title=Fresh&body=x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303, "redirect is passed, not followed");
    assert_eq!(r.headers()["location"], "Fresh");
}

#[tokio::test]
async fn identity_and_token_headers_are_not_forwarded() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Hello"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&w)
        .await;
    let app = spawn(Some(WikiProxy::new(&w.uri())), Some("t0ken")).await;

    let r = client()
        .get(format!("{app}/wiki/Hello"))
        .header("authorization", "Bearer t0ken")
        .header("x-identity", "admin")
        .header("cookie", "a=b")
        .send()
        .await
        .unwrap();

    assert_eq!(r.status(), 200);
    let sent = &w.received_requests().await.unwrap()[0];
    for h in ["authorization", "x-identity", "cookie"] {
        assert!(!sent.headers.contains_key(h), "{h} must not reach the wiki");
    }
}

#[tokio::test]
async fn dot_segments_and_unknown_methods_are_rejected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let w = MockServer::start().await;
    let app = spawn(Some(WikiProxy::new(&w.uri())), None).await;
    let addr = app.strip_prefix("http://").unwrap();

    for req in [
        "GET /wiki/a/%2E%2E/b HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n",
        "DELETE /wiki/Hello HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n",
    ] {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = String::new();
        s.read_to_string(&mut buf).await.unwrap();
        assert!(
            buf.starts_with("HTTP/1.0 400") || buf.starts_with("HTTP/1.0 405"),
            "{req}: {buf}"
        );
    }
    assert!(w.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn wiki_not_configured_or_down() {
    let app = spawn(None, None).await;
    let r = client()
        .get(format!("{app}/wiki/Hello"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 503);
    assert_eq!(
        r.json::<Value>().await.unwrap(),
        json!({"error": "wiki (sausagewiki) is not configured"})
    );

    let app = spawn(Some(WikiProxy::new("http://127.0.0.1:1")), None).await;
    let r = client()
        .get(format!("{app}/wiki/Hello"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 502);
    assert_eq!(
        r.json::<Value>().await.unwrap(),
        json!({"error": "wiki (sausagewiki) unavailable"})
    );
}

#[tokio::test]
async fn wiki_pages_get_csp_and_nosniff() {
    let w = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/Hello"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<p>x</p>", "text/html"))
        .mount(&w)
        .await;
    let app = spawn(Some(WikiProxy::new(&w.uri())), None).await;

    let r = client()
        .get(format!("{app}/wiki/Hello"))
        .send()
        .await
        .unwrap();

    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(!csp.contains("unsafe-inline"), "{csp}");
}

#[tokio::test]
async fn cross_origin_writes_are_rejected_before_the_wiki() {
    let w = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/Hello"))
        .respond_with(ResponseTemplate::new(303).insert_header("location", "Hello"))
        .mount(&w)
        .await;
    let app = spawn(Some(WikiProxy::new(&w.uri())), None).await;
    let post = |origin: Option<String>| {
        let mut r = client()
            .post(format!("{app}/wiki/Hello"))
            .header("content-type", "application/x-www-form-urlencoded")
            .body("base_revision=1&title=Hello&body=pwned");
        if let Some(o) = origin {
            r = r.header("origin", o);
        }
        r.send()
    };

    for evil in [
        "http://evil.example",
        "null",
        &format!("{app}.evil.example"),
    ] {
        let r = post(Some(evil.to_string())).await.unwrap();
        assert_eq!(r.status(), 403, "origin {evil}");
    }
    assert!(
        w.received_requests().await.unwrap().is_empty(),
        "nothing reached the wiki"
    );

    assert_eq!(
        post(Some(app.clone())).await.unwrap().status(),
        303,
        "same origin passes"
    );
    assert_eq!(
        post(None).await.unwrap().status(),
        303,
        "non-browser client passes"
    );
}
