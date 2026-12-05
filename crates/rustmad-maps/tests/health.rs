use rustmad_maps::{config::Config, http, AppState};
use std::sync::Arc;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

async fn serve() -> String {
    let dir = tempfile::tempdir().unwrap().keep();
    let p = dir.join("maps.toml");
    std::fs::write(
        &p,
        format!("token = \"{TOKEN}\"\ndir = \"{}\"\n", dir.display()),
    )
    .unwrap();
    let cfg = Config::load(&p).unwrap();
    let app = http::router(Arc::new(AppState::new(cfg)));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn health_open_api_needs_token() {
    let base = serve().await;
    let c = reqwest::Client::new();
    assert_eq!(
        c.get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        c.get(format!("{base}/api/state"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let wrong = c
        .get(format!("{base}/api/state"))
        .bearer_auth("x".repeat(32))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
    let ok = c
        .get(format!("{base}/api/state"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
}
