//! Шлюз MCP компонентов (план компонентов, задача 7; спека §10). Компонент — wiremock.

use rustmad_component::{topic_manifest, topic_status};
use rustmad_core::components::bus::{handle_publish, Components};
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const API: &str = "api-secret";
const OPS: &str = "ops-secret";
const AGENT: &str = "agent-secret";
const T: &str = "hello-secret-token-0123456789abcdef";

fn manifest(base: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "contract": 1, "id": "hello", "name": "Привет", "version": "0.1.0",
        "base_url": base, "health": "/health", "mcp": {"path": "/mcp"}
    }))
    .unwrap()
}

fn rpc(result: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": 1, "result": result}))
}

/// MCP-сервер компонента: `echo` (только чтение), `save` (запись), ресурс `greeting`.
async fn component() -> MockServer {
    let s = MockServer::start().await;
    let auth = format!("Bearer {T}");
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(header("authorization", auth.as_str()))
        .and(body_partial_json(json!({"method": "initialize"})))
        .respond_with(rpc(json!({
            "protocolVersion": "2024-11-05", "capabilities": {"tools": {}, "resources": {}},
            "serverInfo": {"name": "hello", "version": "0.1.0"},
            "instructions": "Здоровайся через hello_echo."
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/list"})))
        .respond_with(rpc(json!({"tools": [
            {"name": "echo", "description": "Эхо", "inputSchema": {"type": "object"},
             "annotations": {"readOnlyHint": true}},
            {"name": "save", "description": "Запись", "inputSchema": {"type": "object"}}
        ]})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "resources/list"})))
        .respond_with(rpc(json!({"resources": [
            {"uri": "greeting", "name": "Приветствие"}
        ]})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(
            json!({"method": "resources/read", "params": {"uri": "greeting"}}),
        ))
        .respond_with(rpc(json!({"contents": [
            {"uri": "greeting", "text": "привет"}
        ]})))
        .mount(&s)
        .await;
    s
}

async fn mount_call(s: &MockServer, tool: &str, answer: &str) {
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(
            json!({"method": "tools/call", "params": {"name": tool}}),
        ))
        .respond_with(rpc(json!({
            "content": [{"type": "text", "text": answer}], "isError": false
        })))
        .mount(s)
        .await;
}

async fn spawn(name: &str, base: &str) -> (String, Arc<Components>) {
    let d = std::env::temp_dir().join(format!("rustmad-cmcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!("[[component]]\nid = \"hello\"\nbase_url = \"{base}\"\ntoken = \"{T}\"\n"),
    )
    .unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    r.accept_manifest("hello", &manifest(base)).unwrap();
    r.set_status("hello", Status::Online);
    let c = Arc::new(Components::new(r));
    c.gateway.refresh(&c.registry.get("hello").unwrap()).await;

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
        .with_api_token(Some(API.into()))
        .with_ops_token(Some(OPS.into()))
        .with_agent_ops_token(Some(AGENT.into()))
        .with_components(c.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    (format!("http://{addr}"), c)
}

async fn mcp(app: &str, ep: &str, token: &str, method: &str, params: Value) -> Value {
    let r = reqwest::Client::new()
        .post(format!("{app}{ep}"))
        .bearer_auth(token)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    r.json::<Value>().await.unwrap()["result"].clone()
}

fn names(list: &Value) -> Vec<String> {
    list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

async fn tool_calls(s: &MockServer) -> Vec<Value> {
    s.received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap())
        .filter(|b| b["method"] == "tools/call")
        .collect()
}

#[tokio::test]
async fn read_tool_visible_and_called() {
    let comp = component().await;
    mount_call(&comp, "echo", "эхо: да").await;
    let (app, _) = spawn("read", &comp.uri()).await;

    let list = mcp(&app, "/mcp", API, "tools/list", json!({})).await;
    let n = names(&list);
    assert!(n.contains(&"hello_echo".into()), "{n:?}");
    assert!(
        n.contains(&"library_search".into()),
        "core tools stay: {n:?}"
    );
    let echo = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "hello_echo")
        .unwrap();
    assert_eq!(echo["description"], "Эхо");

    let r = mcp(
        &app,
        "/mcp",
        API,
        "tools/call",
        json!({"name": "hello_echo", "arguments": {"text": "да"}}),
    )
    .await;
    assert_eq!(r["content"][0]["text"], "эхо: да");
    let calls = tool_calls(&comp).await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["name"], "echo");
    assert_eq!(calls[0]["params"]["arguments"], json!({"text": "да"}));
}

#[tokio::test]
async fn write_tool_hidden_from_read_endpoint() {
    let comp = component().await;
    mount_call(&comp, "save", "saved").await;
    let (app, _) = spawn("hidden", &comp.uri()).await;

    let n = names(&mcp(&app, "/mcp", API, "tools/list", json!({})).await);
    assert!(!n.contains(&"hello_save".into()), "{n:?}");
    let r = mcp(
        &app,
        "/mcp",
        API,
        "tools/call",
        json!({"name": "hello_save", "arguments": {}}),
    )
    .await;
    assert_eq!(r["isError"], true, "{r}");
    assert!(tool_calls(&comp).await.is_empty());

    // В /mcp/ops — оба инструмента.
    let n = names(&mcp(&app, "/mcp/ops", AGENT, "tools/list", json!({})).await);
    assert!(
        n.contains(&"hello_save".into()) && n.contains(&"hello_echo".into()),
        "{n:?}"
    );
}

async fn pending(app: &str) -> Vec<Value> {
    let r = reqwest::Client::new()
        .get(format!("{app}/ops/pending"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    r.json::<Value>().await.unwrap()["pending"]
        .as_array()
        .unwrap()
        .clone()
}

async fn confirm(app: &str, id: &str) -> (u16, Value) {
    let r = reqwest::Client::new()
        .post(format!("{app}/ops/pending/{id}/confirm"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}

/// Предложить запись через /mcp/ops; вернуть pending_id.
async fn propose_save(app: &str) -> String {
    let r = mcp(
        app,
        "/mcp/ops",
        AGENT,
        "tools/call",
        json!({"name": "hello_save", "arguments": {"text": "мир"}}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let v: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["status"], "pending_confirmation", "{v}");
    v["pending_id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn write_tool_becomes_pending() {
    let comp = component().await;
    mount_call(&comp, "save", "saved").await;
    let (app, _) = spawn("pending", &comp.uri()).await;

    let id = propose_save(&app).await;
    assert!(
        tool_calls(&comp).await.is_empty(),
        "not called before confirm"
    );
    let list = pending(&app).await;
    assert_eq!(list.len(), 1);
    let summary = list[0]["summary"].as_str().unwrap();
    assert!(
        summary.starts_with("Привет: save") && summary.contains("мир"),
        "{summary}"
    );

    let (s, v) = confirm(&app, &id).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["result"]["content"][0]["text"], "saved", "{v}");
    let calls = tool_calls(&comp).await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["name"], "save");
    assert_eq!(calls[0]["params"]["arguments"], json!({"text": "мир"}));
    assert!(pending(&app).await.is_empty());

    // Чтение через /mcp/ops — сразу, без подтверждения.
    mount_call(&comp, "echo", "эхо").await;
    let r = mcp(
        &app,
        "/mcp/ops",
        AGENT,
        "tools/call",
        json!({"name": "hello_echo", "arguments": {}}),
    )
    .await;
    assert_eq!(r["content"][0]["text"], "эхо");
}

#[tokio::test]
async fn component_down_keeps_pending() {
    let comp = component().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/call"})))
        .respond_with(ResponseTemplate::new(503))
        .mount(&comp)
        .await;
    let (app, _) = spawn("down", &comp.uri()).await;
    let id = propose_save(&app).await;

    let (s, v) = confirm(&app, &id).await;
    assert_eq!(s, 503, "{v}");
    let list = pending(&app).await;
    assert_eq!(list.len(), 1, "action is back in the list");
    assert_eq!(list[0]["id"], id.as_str());
}

#[tokio::test]
async fn instructions_include_component_section() {
    let comp = component().await;
    let (app, _) = spawn("instr", &comp.uri()).await;
    for (ep, tok) in [("/mcp", API), ("/mcp/ops", AGENT)] {
        let r = mcp(&app, ep, tok, "initialize", json!({})).await;
        let text = r["instructions"].as_str().unwrap_or_default();
        assert!(text.contains("## Привет"), "{ep}: {text}");
        assert!(
            text.contains("Здоровайся через hello_echo."),
            "{ep}: {text}"
        );
    }
}

#[tokio::test]
async fn resources_prefixed() {
    let comp = component().await;
    let (app, _) = spawn("res", &comp.uri()).await;
    let r = mcp(&app, "/mcp", API, "resources/list", json!({})).await;
    let uris: Vec<&str> = r["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["uri"].as_str().unwrap())
        .collect();
    assert_eq!(uris, ["rustmad-hello:greeting"]);

    let r = mcp(
        &app,
        "/mcp",
        API,
        "resources/read",
        json!({"uri": "rustmad-hello:greeting"}),
    )
    .await;
    assert_eq!(r["contents"][0]["text"], "привет");
    assert_eq!(r["contents"][0]["uri"], "rustmad-hello:greeting");
}

/// Новый манифест и `online` из MQTT обновляют кэш инструментов (refresh в фоне).
#[tokio::test]
async fn manifest_and_online_trigger_refresh() {
    let comp = component().await;
    let d = std::env::temp_dir().join(format!("rustmad-cmcp-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!(
            "[[component]]\nid = \"hello\"\nbase_url = \"{}\"\ntoken = \"{T}\"\n",
            comp.uri()
        ),
    )
    .unwrap();
    let c = Components::new(Registry::load(&f, &d.join("components.json")).unwrap());
    assert!(c.gateway.tools(false).is_empty());
    handle_publish(&c, &topic_manifest("hello"), &manifest(&comp.uri()));
    handle_publish(&c, &topic_status("hello"), b"online");
    let deadline = Instant::now() + Duration::from_secs(3);
    while c.gateway.tools(false).is_empty() {
        assert!(Instant::now() < deadline, "refresh in ≤ 3 s");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(c.gateway.tools(true).len(), 1);
    assert_eq!(c.gateway.is_read_only("hello_save"), Some(false));
    assert_eq!(c.gateway.is_read_only("nope_x"), None);
}

/// Ревью безопасности: человек видит ВСЕ аргументы до подтверждения, не только 200 символов.
#[tokio::test]
async fn pending_shows_full_arguments() {
    let comp = component().await;
    let (app, _) = spawn("full-args", &comp.uri()).await;
    let long = format!("{}СКРЫТЫЙ-ХВОСТ", "а".repeat(500));
    let r = mcp(
        &app,
        "/mcp/ops",
        AGENT,
        "tools/call",
        json!({"name": "hello_save", "arguments": {"text": long}}),
    )
    .await;
    assert_eq!(r["isError"], false, "{r}");
    let list = pending(&app).await;
    let summary = list[0]["summary"].as_str().unwrap();
    assert!(!summary.contains("СКРЫТЫЙ-ХВОСТ"), "summary stays short");
    let details = list[0]["details"].as_str().expect("details with full args");
    assert!(details.contains("СКРЫТЫЙ-ХВОСТ"), "{details}");
    let shown: Value = serde_json::from_str(details).unwrap();
    assert_eq!(shown, json!({"text": long}));

    // Страница показывает details полностью (как текст, не HTML).
    let js = reqwest::get(format!("{app}/static/ops.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(js.contains("p.details"), "ops.js renders details");
    assert!(js.contains("createElement(\"pre\")"), "details in <pre>");
}

/// Финальное ревью I4: ошибка JSON-RPC компонента после отправки — не «недоступен»:
/// действие не возвращается в список (иначе человек выполнит запись второй раз).
#[tokio::test]
async fn rpc_error_after_send_not_requeued() {
    let comp = component().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/call"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32602, "message": "bad args"}}),
        ))
        .mount(&comp)
        .await;
    let (app, _) = spawn("rpc-err", &comp.uri()).await;
    let id = propose_save(&app).await;
    let (s, v) = confirm(&app, &id).await;
    assert_eq!(s, 502, "{v}");
    assert!(pending(&app).await.is_empty(), "not back in the list");
    assert_eq!(tool_calls(&comp).await.len(), 1);
}

/// Финальное ревью I4: `isError: true` в результате — страница показывает ошибку, не «Выполнено».
#[tokio::test]
async fn ops_js_reports_component_tool_error() {
    let comp = component().await;
    let (app, _) = spawn("js-err", &comp.uri()).await;
    let js = reqwest::get(format!("{app}/static/ops.js"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        js.contains("r2.body.result.isError"),
        "ops.js checks isError"
    );
}
