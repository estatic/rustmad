//! Задача C.1: инструменты операций — REST (`/ops/*`) и MCP (`/mcp/ops`).

mod common;

use common::fake_qdrant::FakeQdrant;
use common::{FakeEmbeddings, DIM};
use rustmad_core::config::ProviderCfg;
use rustmad_core::curate::Curator;
use rustmad_core::curate::{Manifest, Status};
use rustmad_core::embed::{Embedder, RetryPolicy};
use rustmad_core::http::{router, AppState};
use rustmad_core::ingest::IngestOptions;
use rustmad_core::jobs::IngestService;
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use rustmad_core::translate::Translator;
use rustmad_core::wiki::WikiReader;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "secret";
/// Отдельный токен операций: токен API (он есть у ZeroClaw для `/mcp`) их не открывает.
const OPS: &str = "ops-secret";
/// Токен агента (ZeroClaw) для `/mcp/ops`: предлагает действия, но не подтверждает (ревью I4).
const AGENT: &str = "agent-secret";
const FIXTURE: &str = "wikibooks_be_all_nopic_2017-02.zim";
const CONFIG: &str = r#"# rustmad config — comment must survive
listen = "127.0.0.1:8090"
qdrant_url = "http://q:6333"
embed_model = "nomic-embed-text"
api_token = "keep-me"

[provider]
base_url = "http://ollama:11434" # inline comment
model = "qwen3:8b"

[ui]
theme = "terminal"
"#;

/// Временный каталог теста: библиотека, темы, конфиг.
fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "rustmad-ops-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("library")).unwrap();
    for t in ["terminal", "paper"] {
        std::fs::create_dir_all(d.join("themes").join(t)).unwrap();
        std::fs::write(d.join("themes").join(t).join("theme.css"), "body{}").unwrap();
    }
    std::fs::write(d.join("rustmad.toml"), CONFIG).unwrap();
    d
}

fn add_zim(dir: &Path, name: &str) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(FIXTURE);
    std::fs::copy(src, dir.join("library").join(name)).unwrap();
}

struct App {
    url: String,
    dir: PathBuf,
    qdrant: FakeQdrant,
    _embed: MockServer,
}

async fn spawn() -> App {
    spawn_with(Some(OPS)).await
}

async fn spawn_with(ops_token: Option<&str>) -> App {
    spawn_full(ops_token, None).await
}

/// `curate` — адреса мока LLM и мока вики: курирование включено.
async fn spawn_full(ops_token: Option<&str>, curate: Option<(&str, &str)>) -> App {
    let dir = temp_dir();
    let embed = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(FakeEmbeddings)
        .mount(&embed)
        .await;
    let qdrant = FakeQdrant::start().await;
    let cfg = ProviderCfg {
        base_url: embed.uri(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let embedder = Embedder::new(&cfg, "e").with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::from_millis(1),
    });
    let ingest = IngestService::new(
        QdrantClient::new(&qdrant.uri()).into(),
        Arc::new(embedder),
        dir.join("library"),
        IngestOptions {
            dim: DIM as u64,
            batch_articles: 10,
            embed_batch: 16,
            ..IngestOptions::default()
        },
    );
    let search = SearchService::new(QdrantClient::new(&qdrant.uri()), Embedder::new(&cfg, "e"));
    let state = AppState::new(Arc::new(search))
        .with_lang(rustmad_core::i18n::Lang::Ru)
        .with_ingest(Arc::new(ingest))
        .with_api_token(Some(TOKEN.into()))
        .with_ops_token(ops_token.map(str::to_string))
        .with_agent_ops_token(ops_token.map(|_| AGENT.to_string()))
        .with_ui(dir.join("themes"), "terminal".into())
        .with_config_path(dir.join("rustmad.toml"));
    let state = match curate {
        Some((llm, wiki)) => {
            let provider = ProviderCfg {
                base_url: llm.into(),
                model: "qwen3:8b".into(),
                api_key: None,
                ..Default::default()
            };
            state
                .with_curator(Arc::new(Curator::new(
                    &provider,
                    wiki,
                    dir.join("curated.json"),
                )))
                .with_wiki_reader(Arc::new(WikiReader::new(wiki)))
                .with_translator(Arc::new(Translator::new(
                    &provider,
                    dir.join("translations"),
                )))
        }
        None => state,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    App {
        url: format!("http://{addr}"),
        dir,
        qdrant,
        _embed: embed,
    }
}

async fn post(app: &App, route: &str, body: Value, token: Option<&str>) -> (u16, Value) {
    let mut r = reqwest::Client::new()
        .post(format!("{}{route}", app.url))
        .json(&body);
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.send().await.unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

/// Ждёт конца задачи индексации и возвращает её статус.
async fn wait_job(app: &App, id: &str) -> Value {
    for _ in 0..200 {
        let j: Value = reqwest::Client::new()
            .get(format!("{}/ingest/{id}", app.url))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if j["state"] != "running" {
            return j;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("job {id} did not finish");
}

fn config_text(app: &App) -> String {
    std::fs::read_to_string(app.dir.join("rustmad.toml")).unwrap()
}

// --- Доступ ---

#[tokio::test]
async fn ops_require_token() {
    let app = spawn().await;
    for route in ["/ops/index", "/ops/reindex", "/ops/settings", "/mcp/ops"] {
        let (s, _) = post(&app, route, json!({}), None).await;
        assert_eq!(s, 401, "{route}");
    }
}

#[tokio::test]
async fn api_token_does_not_open_ops_and_ops_token_opens_only_ops() {
    let app = spawn().await;
    for route in ["/ops/index", "/ops/reindex", "/ops/settings", "/mcp/ops"] {
        let (s, _) = post(&app, route, json!({}), Some(TOKEN)).await;
        assert_eq!(s, 401, "api token on {route}");
    }
    let (s, _) = post(
        &app,
        "/mcp",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 401, "ops token on /mcp");
}

#[tokio::test]
async fn ops_are_disabled_without_ops_token() {
    let app = spawn_with(None).await;
    let (s, b) = post(
        &app,
        "/ops/settings",
        json!({"key": "ui.theme", "value": "paper"}),
        Some(TOKEN),
    )
    .await;
    assert_eq!(s, 503, "{b}");
}

// --- ops.index ---

#[tokio::test]
async fn index_zim_into_default_collection() {
    let app = spawn().await;
    add_zim(&app.dir, "books.zim");
    let (s, b) = post(&app, "/ops/index", json!({"zim": "books.zim"}), Some(OPS)).await;
    assert_eq!(s, 202, "{b}");
    let job = wait_job(&app, b["job_id"].as_str().unwrap()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["collection"], "library");
    assert!(!app.qdrant.points("library").is_empty());
}

#[tokio::test]
async fn index_book_resolves_zim_file_and_collection() {
    let app = spawn().await;
    add_zim(&app.dir, "books.zim");
    let (s, b) = post(
        &app,
        "/ops/index",
        json!({"book": "books", "collection": "other"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 202, "{b}");
    let job = wait_job(&app, b["job_id"].as_str().unwrap()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert!(!app.qdrant.points("other").is_empty());
}

#[tokio::test]
async fn index_needs_exactly_one_of_zim_or_book() {
    let app = spawn().await;
    add_zim(&app.dir, "books.zim");
    for body in [json!({}), json!({"zim": "books.zim", "book": "books"})] {
        let (s, b) = post(&app, "/ops/index", body.clone(), Some(OPS)).await;
        assert_eq!(s, 400, "{body} → {b}");
        assert!(b["error"].is_string(), "{b}");
    }
    let (s, _) = post(
        &app,
        "/ops/index",
        json!({"book": "../etc/passwd"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 400);
}

// --- ops.reindex ---

#[tokio::test]
async fn reindex_walks_every_zim_in_library() {
    let app = spawn().await;
    add_zim(&app.dir, "a.zim");
    add_zim(&app.dir, "b.zim");
    let (s, b) = post(
        &app,
        "/ops/reindex",
        json!({"collection": "books"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 202, "{b}");
    let job = wait_job(&app, b["job_id"].as_str().unwrap()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["files_total"], 2, "{job}");
    assert_eq!(job["files_done"], 2, "{job}");
    assert!(!app.qdrant.points("books").is_empty());
}

#[tokio::test]
async fn reindex_of_empty_library_is_rejected() {
    let app = spawn().await;
    let (s, b) = post(
        &app,
        "/ops/reindex",
        json!({"collection": "books"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 400, "{b}");
}

// --- ops.set_setting ---

#[tokio::test]
async fn set_setting_writes_toml_and_keeps_comments() {
    let app = spawn().await;
    let (s, b) = post(
        &app,
        "/ops/settings",
        json!({"key": "provider.model", "value": "qwen3:14b"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["restart_required"], true);
    let text = config_text(&app);
    assert!(text.contains("model = \"qwen3:14b\""), "{text}");
    assert!(
        text.contains("# rustmad config — comment must survive"),
        "{text}"
    );
    assert!(text.contains("# inline comment"), "{text}");
    assert!(text.contains("api_token = \"keep-me\""), "{text}");
}

#[tokio::test]
async fn set_theme_must_exist() {
    let app = spawn().await;
    let (s, _) = post(
        &app,
        "/ops/settings",
        json!({"key": "ui.theme", "value": "paper"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 200);
    assert!(config_text(&app).contains("theme = \"paper\""));
    let (s, _) = post(
        &app,
        "/ops/settings",
        json!({"key": "ui.theme", "value": "nope"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn secrets_and_unknown_keys_are_refused() {
    let app = spawn().await;
    for (key, value) in [
        ("api_token", "x"),
        ("zeroclaw_token", "x"),
        ("provider.api_key", "x"),
        ("embed_model", "bge-m3"),
        ("no.such", "x"),
        // Уводит ключ API провайдера на чужой хост.
        ("provider.base_url", "http://evil.example:11434"),
        // Подменяет агента публичного чата на агента с записью.
        ("zeroclaw_agent", "admin"),
        // Защита от DNS rebinding — только вручную.
        ("allowed_hosts", "evil.example"),
        ("provider.model", "bad model\nx"),
    ] {
        let (s, b) = post(
            &app,
            "/ops/settings",
            json!({"key": key, "value": value}),
            Some(OPS),
        )
        .await;
        assert_eq!(s, 400, "{key}={value:?} → {b}");
    }
    assert_eq!(config_text(&app), CONFIG, "config untouched");
}

// --- MCP ---

async fn rpc(app: &App, route: &str, method: &str, params: Value) -> Value {
    let token = if route == "/mcp/ops" { AGENT } else { TOKEN };
    let (s, b) = post(
        app,
        route,
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
        Some(token),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    b
}

fn tool_names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

/// Операции — только на `/mcp/ops`. Агент публичного чата ходит в `/mcp` и их не видит.
#[tokio::test]
async fn ops_tools_live_only_on_ops_endpoint() {
    let app = spawn().await;
    let ops = tool_names(&rpc(&app, "/mcp/ops", "tools/list", json!({})).await);
    for t in [
        "ops_index",
        "ops_reindex",
        "ops_set_setting",
        "ops_services",
        "ops_job_status",
    ] {
        assert!(ops.contains(&t.to_string()), "{t} in {ops:?}");
    }
    let read = tool_names(&rpc(&app, "/mcp", "tools/list", json!({})).await);
    assert!(read.iter().all(|t| !t.starts_with("ops_")), "{read:?}");
    let init = rpc(&app, "/mcp/ops", "initialize", json!({})).await;
    assert_eq!(init["result"]["serverInfo"]["name"], "rustmad-ops");
}

fn tool_text(resp: &Value) -> (String, bool) {
    (
        resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string(),
        resp["result"]["isError"].as_bool().unwrap(),
    )
}

/// Предложение агента: `pending_id` из текста ответа инструмента.
fn pending_id(resp: &Value) -> String {
    let (text, err) = tool_text(resp);
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["status"], "pending_confirmation", "{v}");
    v["pending_id"].as_str().unwrap().to_string()
}

async fn pending_list(app: &App) -> Value {
    reqwest::Client::new()
        .get(format!("{}/ops/pending", app.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// Инструмент записи агента ничего не выполняет: действие ждёт человека в UI.
#[tokio::test]
async fn mcp_index_waits_for_human_confirmation() {
    let app = spawn().await;
    add_zim(&app.dir, "books.zim");
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_index", "arguments": {"book": "books"}}),
    )
    .await;
    let id = pending_id(&r);
    let list = pending_list(&app).await;
    let items = list["pending"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{list}");
    assert_eq!(items[0]["id"], id.as_str());
    assert!(
        items[0]["summary"].as_str().unwrap().contains("books"),
        "{list}"
    );
    // Ничего не запущено: в qdrant нет коллекции.
    assert!(app.qdrant.vectors("library").is_empty());

    // Токен API не подтверждает.
    let route = format!("/ops/pending/{id}/confirm");
    assert_eq!(post(&app, &route, json!({}), Some(TOKEN)).await.0, 401);
    let (s, body) = post(&app, &route, json!({}), Some(OPS)).await;
    assert_eq!(s, 202, "{body}");
    let job = body["job_id"].as_str().unwrap().to_string();
    assert_eq!(wait_job(&app, &job).await["state"], "done");
    // Повтор — 404: действие одноразовое.
    assert_eq!(post(&app, &route, json!({}), Some(OPS)).await.0, 404);
    assert!(pending_list(&app).await["pending"]
        .as_array()
        .unwrap()
        .is_empty());

    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_job_status", "arguments": {"job_id": job}}),
    )
    .await;
    let (text, err) = tool_text(&r);
    assert!(!err, "{text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["state"],
        "done"
    );
}

#[tokio::test]
async fn mcp_set_setting_waits_and_refuses_bad_keys_at_once() {
    let app = spawn().await;
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_set_setting", "arguments": {"key": "ui.theme", "value": "paper"}}),
    )
    .await;
    let id = pending_id(&r);
    assert!(
        config_text(&app).contains("theme = \"terminal\""),
        "записано до подтверждения"
    );
    let (s, body) = post(
        &app,
        &format!("/ops/pending/{id}/confirm"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 200, "{body}");
    assert!(config_text(&app).contains("theme = \"paper\""));

    // Запрещённый ключ отклоняется сразу, без ожидания.
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_set_setting", "arguments": {"key": "api_token", "value": "x"}}),
    )
    .await;
    assert!(tool_text(&r).1, "{r}");
    assert!(pending_list(&app).await["pending"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn pending_action_can_be_cancelled() {
    let app = spawn().await;
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_reindex", "arguments": {}}),
    )
    .await;
    let id = pending_id(&r);
    let (s, _) = post(
        &app,
        &format!("/ops/pending/{id}/cancel"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        post(
            &app,
            &format!("/ops/pending/{id}/confirm"),
            json!({}),
            Some(OPS)
        )
        .await
        .0,
        404
    );
}

#[tokio::test]
async fn mcp_services_and_unknown_tool() {
    let app = spawn().await;
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_services", "arguments": {}}),
    )
    .await;
    let (text, err) = tool_text(&r);
    assert!(!err, "{text}");
    assert!(
        serde_json::from_str::<Value>(&text).unwrap().is_array(),
        "{text}"
    );
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "library_search", "arguments": {}}),
    )
    .await;
    assert!(
        tool_text(&r).1,
        "read tools are not on the ops endpoint: {r}"
    );
}

/// Неверное имя книги отклоняется сразу; ошибка называет доступные книги.
#[tokio::test]
async fn mcp_index_unknown_book_is_refused_with_hint() {
    let app = spawn().await;
    add_zim(&app.dir, "books_2017-02.zim");
    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_index", "arguments": {"book": "books"}}),
    )
    .await;
    let (text, err) = tool_text(&r);
    assert!(err, "{text}");
    assert!(text.contains("books_2017-02"), "{text}");
    assert!(pending_list(&app).await["pending"]
        .as_array()
        .unwrap()
        .is_empty());
}

// --- Курирование (D.1)

async fn curate_call(app: &App, args: Value) -> Value {
    rpc(
        app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_curate", "arguments": args}),
    )
    .await
}

/// Курирование — тоже предложение: модель и вики не вызываются до подтверждения.
/// После подтверждения задача идёт в фоне; тема без источников — `failed` в манифесте.
#[tokio::test]
async fn mcp_curate_waits_for_confirmation_then_runs_job() {
    let llm = MockServer::start().await;
    let wiki = MockServer::start().await;
    let app = spawn_full(Some(OPS), Some((&llm.uri(), &wiki.uri()))).await;

    let r = curate_call(&app, json!({"topics": ["Ток"], "section": "Физика"})).await;
    let id = pending_id(&r);
    let list = pending_list(&app).await;
    assert!(
        list["pending"][0]["summary"]
            .as_str()
            .unwrap()
            .contains("Ток"),
        "{list}"
    );
    assert!(llm.received_requests().await.unwrap().is_empty());

    let (s, body) = post(
        &app,
        &format!("/ops/pending/{id}/confirm"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 202, "{body}");
    let job = wait_job(&app, body["job_id"].as_str().unwrap()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["progress"]["articles_failed"], 1, "{job}");

    // В пустой библиотеке нет источников: модель не вызвана, тема — failed с причиной.
    assert!(llm.received_requests().await.unwrap().is_empty());
    assert!(wiki.received_requests().await.unwrap().is_empty());
    let m = Manifest::load(&app.dir.join("curated.json")).unwrap();
    let t = m.get("Ток").expect("тема в манифесте");
    assert_eq!(t.status, Status::Failed);
    assert_eq!(t.section, "Физика");
    assert!(t.error.as_deref().unwrap().contains("source"), "{t:?}");
}

#[tokio::test]
async fn mcp_curate_checks_input_at_once() {
    let llm = MockServer::start().await;
    let wiki = MockServer::start().await;
    let app = spawn_full(Some(OPS), Some((&llm.uri(), &wiki.uri()))).await;
    let many: Vec<String> = (0..11).map(|i| format!("t{i}")).collect();
    for args in [
        json!({"topics": []}),
        json!({"topics": [""]}),
        json!({"topics": many}),
        json!({"topics": ["x".repeat(201)]}),
    ] {
        let (text, err) = tool_text(&curate_call(&app, args.clone()).await);
        assert!(err, "{args} → {text}");
    }
    assert!(pending_list(&app).await["pending"]
        .as_array()
        .unwrap()
        .is_empty());

    // Курирование не настроено — понятный отказ.
    let plain = spawn().await;
    let (text, err) = tool_text(&curate_call(&plain, json!({"topics": ["Ток"]})).await);
    assert!(err && text.contains("not configured"), "{text}");
}

async fn translate_call(app: &App, args: Value) -> Value {
    rpc(
        app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_translate", "arguments": args}),
    )
    .await
}

/// Перевод — предложение: модель не вызывается до подтверждения. После подтверждения
/// перевод в кэше, в индексе коллекции источника с языком и открывается в читалке.
#[tokio::test]
async fn mcp_translate_waits_for_confirmation_then_indexes() {
    let llm = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "Ohm law."}}]
        })))
        .mount(&llm)
        .await;
    let wiki = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/zakon-oma"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "<div class=rendered><h1>Закон Ома</h1><article><p>Закон Ома — физический закон.</p></article></div>",
        ))
        .mount(&wiki)
        .await;
    let app = spawn_full(Some(OPS), Some((&llm.uri(), &wiki.uri()))).await;

    let r = translate_call(
        &app,
        json!({"target_lang": "en", "ref": {"page": "zakon-oma"}}),
    )
    .await;
    let id = pending_id(&r);
    let summary = pending_list(&app).await["pending"][0]["summary"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        summary.contains("zakon-oma") && summary.contains("en"),
        "{summary}"
    );
    assert!(llm.received_requests().await.unwrap().is_empty());

    let (s, body) = post(
        &app,
        &format!("/ops/pending/{id}/confirm"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 202, "{body}");
    let job = wait_job(&app, body["job_id"].as_str().unwrap()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["progress"]["articles_done"], 1, "{job}");

    let points = app.qdrant.points("wiki");
    assert_eq!(points.len(), 1, "{points:?}");
    let src = &points[0].1["sources"][0];
    assert_eq!(src["lang"], "en", "{src}");
    let url = src["url"].as_str().unwrap();

    // Читалка перевода публична: язык, пометка машинного перевода, ссылка на оригинал.
    let r = reqwest::get(format!("{}{url}", app.url)).await.unwrap();
    assert_eq!(r.status(), 200);
    let html = r.text().await.unwrap();
    assert!(html.contains("lang=\"en\""), "{html}");
    assert!(html.contains("<p>Ohm law.</p>"), "{html}");
    assert!(html.contains("Машинный перевод"), "{html}");
    assert!(html.contains("/reader/wiki?page=zakon-oma"), "{html}");
}

#[tokio::test]
async fn mcp_translate_checks_input_at_once() {
    let llm = MockServer::start().await;
    let wiki = MockServer::start().await;
    let app = spawn_full(Some(OPS), Some((&llm.uri(), &wiki.uri()))).await;
    for args in [
        json!({"target_lang": "../x", "ref": {"page": "a"}}),
        json!({"target_lang": "en", "ref": {"page": "_new"}}),
        json!({"target_lang": "en", "ref": {}}),
        json!({"target_lang": "en", "ref": {"book": "", "path": "A/x"}}),
    ] {
        let (text, err) = tool_text(&translate_call(&app, args.clone()).await);
        assert!(err, "{args} → {text}");
    }
    assert!(pending_list(&app).await["pending"]
        .as_array()
        .unwrap()
        .is_empty());

    // Неверный ключ — 400 (путь кэша не строится); нет перевода — 404.
    for (q, code) in [
        ("lang=en&key=..%2F..%2Fetc", 400),
        ("lang=..&key=", 400),
        (&*format!("lang=en&key={}", "0".repeat(64)), 404),
    ] {
        let r = reqwest::get(format!("{}/reader/translation?{q}", app.url))
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), code, "{q}");
    }

    // Перевод не настроен — понятный отказ.
    let plain = spawn().await;
    let (text, err) = tool_text(
        &translate_call(&plain, json!({"target_lang": "en", "ref": {"page": "a"}})).await,
    );
    assert!(err && text.contains("not configured"), "{text}");
}

/// Подтверждение во время другой задачи: 409, а действие остаётся в списке ожидающих.
/// После конца задачи его можно подтвердить снова (ревью I2).
#[tokio::test]
async fn confirm_while_busy_keeps_pending_action() {
    let llm = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({
                    "choices": [{"message": {"role": "assistant", "content": "Ohm law."}}]
                }))
                .set_delay(Duration::from_millis(800)),
        )
        .mount(&llm)
        .await;
    let wiki = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/zakon-oma"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "<div class=rendered><h1>Закон Ома</h1><article><p>Текст.</p></article></div>",
        ))
        .mount(&wiki)
        .await;
    let app = spawn_full(Some(OPS), Some((&llm.uri(), &wiki.uri()))).await;
    let args = json!({"target_lang": "en", "ref": {"page": "zakon-oma"}});
    let first = pending_id(&translate_call(&app, args.clone()).await);
    let second = pending_id(
        &translate_call(
            &app,
            json!({"target_lang": "de", "ref": {"page": "zakon-oma"}}),
        )
        .await,
    );

    let (s, body) = post(
        &app,
        &format!("/ops/pending/{first}/confirm"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 202, "{body}");
    let job = body["job_id"].as_str().unwrap().to_string();
    let (s, body) = post(
        &app,
        &format!("/ops/pending/{second}/confirm"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 409, "{body}");
    let list = pending_list(&app).await;
    assert!(
        list.to_string().contains(&second),
        "действие не потеряно: {list}"
    );

    wait_job(&app, &job).await;
    let (s, body) = post(
        &app,
        &format!("/ops/pending/{second}/confirm"),
        json!({}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 202, "{body}");
}

/// Токен агента и токен человека не взаимозаменяемы: агент с украденным токеном
/// не подтвердит своё же предложение, а токен человека не открывает MCP агента.
#[tokio::test]
async fn agent_and_human_tokens_are_split() {
    let app = spawn().await;
    let (s, b) = post(
        &app,
        "/mcp/ops",
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 401, "токен человека на /mcp/ops: {b}");

    let r = rpc(
        &app,
        "/mcp/ops",
        "tools/call",
        json!({"name": "ops_reindex", "arguments": {}}),
    )
    .await;
    let id = pending_id(&r);
    let (s, b) = post(
        &app,
        &format!("/ops/pending/{id}/confirm"),
        json!({}),
        Some(AGENT),
    )
    .await;
    assert_eq!(s, 401, "токен агента на подтверждении: {b}");
    let (s, _) = post(
        &app,
        "/ops/settings",
        json!({"key": "ui.theme", "value": "paper"}),
        Some(AGENT),
    )
    .await;
    assert_eq!(s, 401);
    assert!(pending_list(&app).await.to_string().contains(&id));
}

/// v3 F.2: автоиндекс — булева настройка в таблице `[ingest]`; комментарии файла целы.
#[tokio::test]
async fn set_auto_index_writes_ingest_table() {
    let app = spawn().await;
    let (s, b) = post(
        &app,
        "/ops/settings",
        json!({"key": "ingest.auto_index", "value": "true"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 200, "{b}");
    let text = config_text(&app);
    assert!(
        text.contains("[ingest]") && text.contains("auto_index = true"),
        "{text}"
    );
    assert!(
        text.contains("# rustmad config — comment must survive"),
        "{text}"
    );
    let cfg = rustmad_core::config::Config::from_toml_str(&text, |_| None).unwrap();
    assert!(cfg.ingest.auto_index);

    let (s, _) = post(
        &app,
        "/ops/settings",
        json!({"key": "ingest.auto_index", "value": "да"}),
        Some(OPS),
    )
    .await;
    assert_eq!(s, 400);
}

/// v3 F.2: текущие значения настроек — для формы (поле модели не пустое).
#[tokio::test]
async fn get_settings_shows_current_values() {
    let app = spawn().await;
    let r = reqwest::Client::new()
        .get(format!("{}/ops/settings", app.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["provider.model"], "qwen3:8b", "{v}");
    assert_eq!(v["ui.theme"], "terminal", "{v}");
    assert_eq!(v["ingest.auto_index"], false, "{v}");
    assert!(v.get("api_token").is_none(), "секреты не отдаются: {v}");
    let r = reqwest::get(format!("{}/ops/settings", app.url))
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
}
