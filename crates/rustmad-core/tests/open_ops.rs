//! Требование пользователя (2026-11-18): в UI никаких токенов — файлы загружаются просто так.
//! Режим `ui.open_ops`: операции UI (`/ops/*`) открыты в LAN; защита — проверка Host,
//! отказ запросам с чужого Origin, лимит nginx. MCP агента (`/mcp/ops`) — по-прежнему токен.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::files::FileStore;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use std::sync::Arc;

async fn spawn(open: bool) -> String {
    // One folder per call: the tests of this file run in parallel, and a shared folder
    // was wiped by another test's remove_dir_all (upload → 500 on CI).
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rustmad-open-{open}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("library")).unwrap();
    std::fs::write(
        dir.join("rustmad.toml"),
        "qdrant_url = \"http://q\"\nembed_model = \"e\"\n[provider]\nbase_url = \"http://p\"\nmodel = \"m\"\n",
    )
    .unwrap();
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
        .with_agent_ops_token(Some("agent-secret".into()))
        .with_allowed_hosts(vec!["rustmad.home".into()])
        .with_files(Arc::new(FileStore::new(
            dir.join("library"),
            dir.join("files.json"),
        )))
        .with_ui(std::env::temp_dir(), "terminal".into())
        .with_config_path(dir.join("rustmad.toml"))
        .with_open_ops(open);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    format!("http://{addr}")
}

/// Cookie сеанса UI: браузер получает её, открыв любую страницу.
async fn ui_cookie(app: &str) -> String {
    let r = reqwest::get(format!("{app}/ui/files")).await.unwrap();
    let c = r
        .headers()
        .get("set-cookie")
        .expect("страница UI выдаёт cookie")
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        c.contains("HttpOnly") && c.contains("SameSite=Strict"),
        "{c}"
    );
    c.split(';').next().unwrap().to_string()
}

fn upload(app: &str, name: &str, cookie: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{app}/ops/upload?name={name}"))
        .header("content-type", "application/octet-stream")
        .header("cookie", cookie)
        .body("# T\n\ntext")
}

#[tokio::test]
async fn open_ops_need_no_token() {
    let app = spawn(true).await;
    let c = ui_cookie(&app).await;
    assert_eq!(
        upload(&app, "a.md", &c)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        201
    );
    let r = reqwest::Client::new()
        .get(format!("{app}/ops/files"))
        .header("cookie", &c)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let r = reqwest::Client::new()
        .post(format!("{app}/ops/settings"))
        .header("cookie", &c)
        .json(&serde_json::json!({"key": "ingest.auto_index", "value": "true"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    // MCP агента — только с токеном агента.
    let r = reqwest::Client::new()
        .post(format!("{app}/mcp/ops"))
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
}

#[tokio::test]
async fn open_ops_still_reject_foreign_origin_and_host() {
    let app = spawn(true).await;
    let c = ui_cookie(&app).await;
    let r = upload(&app, "b.md", &c)
        .header("origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403, "запрос с чужого сайта");
    let r = upload(&app, "c.md", &c)
        .header("host", "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403, "DNS rebinding");
}

#[tokio::test]
async fn closed_ops_still_need_token() {
    let app = spawn(false).await;
    assert_eq!(
        upload(&app, "a.md", "")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
}

#[tokio::test]
async fn open_ops_page_has_no_token_form() {
    let app = spawn(true).await;
    let html = reqwest::get(format!("{app}/ui/files"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("data-ops-open=\"1\""), "{html}");
    assert!(
        html.contains("<form id=\"ops-auth\" class=\"ops-auth\" hidden>"),
        "{html}"
    );
    let app = spawn(false).await;
    let html = reqwest::get(format!("{app}/ui/files"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!html.contains("data-ops-open=\"1\"") && html.contains("type=\"password\""));
}

/// Без cookie сеанса UI (агент, curl) открытые операции закрыты: агент не подтвердит
/// своё же предложение (ревью v2 I4), даже без токенов в UI.
#[tokio::test]
async fn open_ops_need_ui_session_cookie() {
    let app = spawn(true).await;
    let post = |path: &str, cookie: &str| {
        reqwest::Client::new()
            .post(format!("{app}{path}"))
            .header("cookie", cookie.to_string())
            .json(&serde_json::json!({}))
            .send()
    };
    assert_eq!(
        post("/ops/pending/x/confirm", "")
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        post("/ops/pending/x/confirm", "rustmad_ui=forged")
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        upload(&app, "z.md", "")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    // Скрипт с токеном операций человека — тоже проходит; токен агента — нет.
    let r = upload(&app, "t.md", "")
        .bearer_auth("ops-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 201);
    let r = upload(&app, "u.md", "")
        .bearer_auth("agent-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
    let c = ui_cookie(&app).await;
    assert_eq!(
        post("/ops/pending/x/confirm", &c)
            .await
            .unwrap()
            .status()
            .as_u16(),
        404,
        "с cookie — дальше, к самому действию"
    );
}
