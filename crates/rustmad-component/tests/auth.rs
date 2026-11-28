//! Слой токена компонента: `health` публичен, остальное — `Bearer <токен>`.

use axum::routing::get;
use axum::Router;
use rustmad_component::auth::require_token;

const TOKEN: &str = "hello-secret-token-0123456789abcdef";

#[tokio::test]
async fn health_public_rest_needs_token() {
    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/api/x", get(|| async { "x" }));
    let app = require_token(app, TOKEN.into(), "/health");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let http = reqwest::Client::new();
    let get = |p: &str, t: Option<&str>| {
        let mut r = http.get(format!("http://{a}{p}"));
        if let Some(t) = t {
            r = r.bearer_auth(t);
        }
        r.send()
    };
    assert_eq!(get("/health", None).await.unwrap().status(), 200);
    assert_eq!(get("/api/x", None).await.unwrap().status(), 401);
    assert_eq!(get("/api/x", Some("wrong")).await.unwrap().status(), 401);
    assert_eq!(
        get("/missing", None).await.unwrap().status(),
        401,
        "unknown path too"
    );
    let r = get("/api/x", Some(TOKEN)).await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), "x");
}
