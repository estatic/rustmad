//! Передача `/c/<id>/…` компоненту (план компонентов, задача 4; спека §8).
//! Компонент — wiremock.

use rustmad_core::components::bus::Components;
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "maps-secret-token-0123456789abcdef";
const DEAD_TOKEN: &str = "dead-secret-token-0123456789abcdef";
/// Адрес без ответа: соединение не устанавливается.
const DEAD: &str = "http://10.255.255.1:9";

fn manifest(id: &str, base: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "contract": 1, "id": id, "name": "Карты", "version": "0.1.0",
        "base_url": base, "health": "/health",
        "menu": [{"label": "Карты", "path": "/", "order": 70}],
        "ui": {"pages": "/ui", "static": "/static"},
        "public": "/public"
    }))
    .unwrap()
}

/// Ядро с компонентами `maps` (wiremock), `dead` (адрес без ответа) и `bare` (без манифеста).
async fn spawn(name: &str, base: &str, open: bool) -> (String, Arc<Components>) {
    let d = std::env::temp_dir().join(format!("rustmad-proxy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!(
            "[[component]]\nid = \"maps\"\nbase_url = \"{base}\"\ntoken = \"{TOKEN}\"\n\
             [[component]]\nid = \"dead\"\nbase_url = \"{DEAD}\"\ntoken = \"{DEAD_TOKEN}\"\n\
             [[component]]\nid = \"bare\"\nbase_url = \"http://127.0.0.1:1\"\ntoken = \"{DEAD_TOKEN}\"\n"
        ),
    )
    .unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    r.accept_manifest("maps", &manifest("maps", base)).unwrap();
    r.accept_manifest("dead", &manifest("dead", DEAD)).unwrap();
    r.set_status("maps", Status::Online);
    let c = Arc::new(Components::new(r));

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
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_api_token(Some("secret".into()))
        .with_ops_token(Some("ops-secret".into()))
        .with_allowed_hosts(vec!["rustmad.home".into()])
        .with_open_ops(open)
        .with_components(c.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    (format!("http://{addr}"), c)
}

fn no_redirect() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test]
async fn page_wrapped_in_core_shell() {
    let comp = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ui/region"))
        .and(query_param("z", "5"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw("<p id=x>регион</p>", "text/html; charset=utf-8"),
        )
        .expect(1)
        .mount(&comp)
        .await;
    let (app, _) = spawn("page", &comp.uri(), true).await;

    let r = reqwest::get(format!("{app}/c/maps/region?z=5"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.headers()["content-security-policy"].to_str().unwrap(),
        "script-src 'self'"
    );
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    // Открытый режим: страница компонента, как страницы UI, выдаёт cookie сеанса для api.
    assert!(r
        .headers()
        .get("set-cookie")
        .is_some_and(|c| c.to_str().unwrap().starts_with("rustmad_ui=")));
    let body = r.text().await.unwrap();
    assert!(body.starts_with("<!doctype html>"), "{body}");
    assert!(body.contains("rustmad</a> · Карты"), "{body}");
    assert!(body.contains("<nav class=\"menu\""), "{body}");
    assert!(body.contains("<p id=x>регион</p>"), "{body}");
    assert!(body.contains("/theme.css"), "{body}");

    // `/c/<id>` → `/c/<id>/` (308).
    let r = no_redirect()
        .get(format!("{app}/c/maps"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 308);
    assert_eq!(r.headers()["location"], "/c/maps/");
}

#[tokio::test]
async fn non_html_or_error_page_passed_as_is() {
    let comp = MockServer::start().await;
    Mock::given(path("/ui/missing"))
        .respond_with(ResponseTemplate::new(404).set_body_string("{\"error\":\"нет\"}"))
        .mount(&comp)
        .await;
    let (app, _) = spawn("page-err", &comp.uri(), false).await;
    let r = reqwest::get(format!("{app}/c/maps/missing")).await.unwrap();
    assert_eq!(r.status(), 404);
    assert_eq!(r.text().await.unwrap(), "{\"error\":\"нет\"}");
}

#[tokio::test]
async fn api_needs_core_auth_and_forwards_token() {
    let comp = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/routes"))
        .and(query_param("mode", "fast"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(header("content-type", "application/json"))
        .respond_with(ResponseTemplate::new(202).set_body_raw("{\"job\":7}", "application/json"))
        .mount(&comp)
        .await;
    let (app, _) = spawn("api", &comp.uri(), false).await;
    let url = format!("{app}/c/maps/api/routes?mode=fast");
    let http = reqwest::Client::new();

    // Без токена операций — 401, компонент не вызван.
    let r = http
        .post(&url)
        .header("content-type", "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // Токен API (не операций) тоже не подходит.
    let r = http
        .post(&url)
        .bearer_auth("secret")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert!(comp.received_requests().await.unwrap().is_empty());

    // С токеном операций — компонент видит свой токен, тело и метод; cookie не передана.
    let r = http
        .post(&url)
        .bearer_auth("ops-secret")
        .header("content-type", "application/json")
        .header("cookie", "rustmad_ui=abc")
        .body("{\"from\":\"A\"}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 202);
    assert_eq!(r.headers()["content-type"], "application/json");
    assert_eq!(r.text().await.unwrap(), "{\"job\":7}");
    let seen = comp.received_requests().await.unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].body, b"{\"from\":\"A\"}");
    assert!(seen[0].headers.get("cookie").is_none(), "no user cookie");
    assert_eq!(
        seen[0].headers["authorization"],
        format!("Bearer {TOKEN}").as_str()
    );
}

#[tokio::test]
async fn public_and_static_without_auth() {
    let comp = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/static/app.js"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw("console.log(1)", "text/javascript")
                .insert_header("cache-control", "max-age=60"),
        )
        .mount(&comp)
        .await;
    Mock::given(method("GET"))
        .and(path("/public/tiles/3/4/5.png"))
        .and(header("range", "bytes=0-3"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(
            ResponseTemplate::new(206)
                .set_body_raw(vec![1u8, 2, 3, 4], "image/png")
                .insert_header("content-range", "bytes 0-3/100")
                .insert_header("accept-ranges", "bytes")
                .insert_header("content-encoding", "identity")
                .insert_header("x-internal", "secret"),
        )
        .mount(&comp)
        .await;
    let (app, _) = spawn("public", &comp.uri(), false).await;

    let r = reqwest::get(format!("{app}/c/maps/static/app.js"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/javascript");
    assert_eq!(r.headers()["cache-control"], "max-age=60");
    assert_eq!(r.text().await.unwrap(), "console.log(1)");

    let r = reqwest::Client::new()
        .get(format!("{app}/c/maps/public/tiles/3/4/5.png"))
        .header("range", "bytes=0-3")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.headers()["content-range"], "bytes 0-3/100");
    assert_eq!(r.headers()["accept-ranges"], "bytes");
    assert_eq!(r.headers()["content-encoding"], "identity");
    assert!(r.headers().get("x-internal").is_none());
    assert_eq!(r.bytes().await.unwrap().as_ref(), &[1u8, 2, 3, 4]);
}

#[tokio::test]
async fn offline_or_unknown_is_503_or_404() {
    let comp = MockServer::start().await;
    let (app, c) = spawn("offline", &comp.uri(), false).await;

    let r = reqwest::get(format!("{app}/c/nope/")).await.unwrap();
    assert_eq!(r.status(), 404);
    let r = reqwest::get(format!("{app}/c/bare/")).await.unwrap();
    assert_eq!(r.status(), 503, "no manifest");

    c.registry.set_status("maps", Status::Offline);
    let r = reqwest::get(format!("{app}/c/maps/static/a.js"))
        .await
        .unwrap();
    assert_eq!(r.status(), 503);
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!(body["error"], "компонент Карты недоступен");
    assert!(comp.received_requests().await.unwrap().is_empty());
}

/// Обход через `..`: `static/../api` не должен попасть в `/api` компонента без проверки ядра.
#[tokio::test]
async fn dot_segments_rejected() {
    let comp = MockServer::start().await;
    let (app, _) = spawn("dots", &comp.uri(), false).await;
    for p in [
        "static/../api/x",
        "static/%2e%2e/api/x",
        "public/.%2E/api/x",
        "static/..%5capi%5cx",
        "region/./x",
        // Финальное ревью: Tomcat/Jetty понимают `..;` как `..`; пробел и управляющие символы.
        "static/..;/api/x",
        "static/..%20/api/x",
        "static/a;b",
        "static/a%09b",
        "static/.%20./api/x",
    ] {
        assert_eq!(raw_get(&app, &format!("/c/maps/{p}")).await, 400, "{p}");
    }
    assert!(comp.received_requests().await.unwrap().is_empty());
}

/// Ревью безопасности: при `ui.pages = "/"` и `static = "/"` закодированный или удвоенный путь
/// не должен дойти до `/api` компонента без проверки ядра.
#[tokio::test]
async fn root_prefixes_cannot_reach_api() {
    let comp = MockServer::start().await;
    let (app, c) = spawn("root", &comp.uri(), false).await;
    let m = serde_json::to_vec(&json!({
        "contract": 1, "id": "maps", "name": "Карты", "version": "0.1.0",
        "base_url": comp.uri(), "health": "/health",
        "ui": {"pages": "/", "static": "/"}, "public": "/"
    }))
    .unwrap();
    c.registry.accept_manifest("maps", &m).unwrap();
    for p in [
        "/c/maps/%61pi/x",
        "/c/maps/API/x",
        "/c/maps//api/x",
        "/c/maps/static/api/x",
        "/c/maps/static/%61pi/x",
        "/c/maps/public/api/x",
        "/c/maps/static/x%2f..%2fapi",
        "/c/maps/region%2fx",
        "/c/maps/static//x",
        "/c/maps/api;x/y",
        "/c/maps/%61pi%3b/y",
        "/c/maps/static/api;v=1/y",
        "/c/maps/api./y",
        "/c/maps/api%20/y",
        "/c/maps/static/api%09/y",
    ] {
        let s = raw_get(&app, p).await;
        assert!(s == 400 || s == 401, "{p}: {s}");
    }
    assert!(comp.received_requests().await.unwrap().is_empty());
}

/// Ревью безопасности: ответ компонента с адреса ядра — без встроенных скриптов и угадывания типа.
#[tokio::test]
async fn streamed_responses_have_csp_and_nosniff() {
    let comp = MockServer::start().await;
    Mock::given(path("/static/evil.html"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("<script>alert(1)</script>", "text/html"),
        )
        .mount(&comp)
        .await;
    let (app, _) = spawn("csp", &comp.uri(), false).await;
    let r = reqwest::get(format!("{app}/c/maps/static/evil.html"))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-security-policy"], "script-src 'self'");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
}

/// GET без нормализации пути (reqwest сокращает `..` и `%2e%2e` сам). Возвращает код ответа.
async fn raw_get(app: &str, path: &str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = app.strip_prefix("http://").unwrap();
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(
        format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let head = String::from_utf8_lossy(&buf);
    head.split(' ').nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn slow_component_is_503_in_time() {
    let comp = MockServer::start().await;
    Mock::given(path("/ui/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw("<p>late</p>", "text/html")
                .set_delay(Duration::from_secs(40)),
        )
        .mount(&comp)
        .await;
    let (app, _) = spawn("slow", &comp.uri(), false).await;

    let slow = async {
        let t = Instant::now();
        let r = reqwest::get(format!("{app}/c/maps/slow")).await.unwrap();
        (r.status(), t.elapsed())
    };
    let dead = async {
        let t = Instant::now();
        let r = reqwest::get(format!("{app}/c/dead/static/a.js"))
            .await
            .unwrap();
        (r.status(), t.elapsed())
    };
    let ((s1, t1), (s2, t2)) = tokio::join!(slow, dead);
    assert_eq!(s1, 503);
    assert!(t1 <= Duration::from_secs(31), "{t1:?}");
    assert_eq!(s2, 503);
    assert!(t2 <= Duration::from_secs(6), "{t2:?}");
}
