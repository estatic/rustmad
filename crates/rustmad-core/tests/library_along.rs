//! MCP `library_along` (maps 3c): the core asks the maps component for the route line
//! (hidden `geometry` flag) and answers with articles along it. Component — wiremock.

use rustmad_core::components::bus::Components;
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::geoindex::SharedGeo;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const API: &str = "api-secret";
const T: &str = "maps-secret-token-0123456789abcdef";
const SUMMARY: &str = "Route: 56 km, about 45 min; bridges 3, tunnels 0, ferries 0.";

fn rpc(result: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": 1, "result": result}))
}

/// Maps component: `route` (read only) answers JSON with the line when `geometry` is set.
async fn maps(route_answer: Value) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "initialize"})))
        .respond_with(rpc(json!({
            "protocolVersion": "2024-11-05", "capabilities": {"tools": {}},
            "serverInfo": {"name": "maps", "version": "0.1.0"}
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/list"})))
        .respond_with(rpc(json!({"tools": [
            {"name": "route", "description": "Route", "inputSchema": {"type": "object"},
             "annotations": {"readOnlyHint": true}}
        ]})))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(
            json!({"method": "tools/call", "params": {"name": "route"}}),
        ))
        .respond_with(rpc(route_answer))
        .mount(&s)
        .await;
    s
}

fn ok_route() -> Value {
    let text = json!({"summary": SUMMARY,
        "geometry": [[15.9775, 45.8131], [15.5553, 45.4929]]})
    .to_string();
    json!({"content": [{"type": "text", "text": text}], "isError": false})
}

async fn spawn(name: &str, maps_base: Option<&str>) -> String {
    let d = std::env::temp_dir().join(format!("rustmad-along-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("geo")).unwrap();
    std::fs::write(
        d.join("geo/wiki_hr.jsonl"),
        [
            r#"{"lat":45.8131,"lon":15.9775,"path":"A/Zagreb","title":"Zagreb"}"#,
            r#"{"lat":45.4929,"lon":15.5553,"path":"A/Karlovac","title":"Karlovac"}"#,
            r#"{"lat":43.5081,"lon":16.4402,"path":"A/Split","title":"Split"}"#,
        ]
        .join("\n"),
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
    let mut state = AppState::new(Arc::new(search))
        .with_api_token(Some(API.into()))
        .with_geo(Arc::new(SharedGeo::new(d.clone())));
    if let Some(base) = maps_base {
        let f = d.join("components.toml");
        std::fs::write(
            &f,
            format!("[[component]]\nid = \"maps\"\nbase_url = \"{base}\"\ntoken = \"{T}\"\n"),
        )
        .unwrap();
        let r = Registry::load(&f, &d.join("components.json")).unwrap();
        let manifest = serde_json::to_vec(&json!({
            "contract": 1, "id": "maps", "name": "Maps", "version": "0.1.0",
            "base_url": base, "health": "/health", "mcp": {"path": "/mcp"}
        }))
        .unwrap();
        r.accept_manifest("maps", &manifest).unwrap();
        r.set_status("maps", Status::Online);
        let c = Arc::new(Components::new(r));
        c.gateway.refresh(&c.registry.get("maps").unwrap()).await;
        state = state.with_components(c);
    }
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    format!("http://{a}")
}

async fn mcp(app: &str, method: &str, params: Value) -> Value {
    let r = reqwest::Client::new()
        .post(format!("{app}/mcp"))
        .bearer_auth(API)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    r.json::<Value>().await.unwrap()["result"].clone()
}

async fn along(app: &str, args: Value) -> (String, bool) {
    let r = mcp(
        app,
        "tools/call",
        json!({"name": "library_along", "arguments": args}),
    )
    .await;
    (
        r["content"][0]["text"].as_str().unwrap_or("").to_string(),
        r["isError"].as_bool().unwrap_or(false),
    )
}

#[tokio::test]
async fn articles_along_the_route_in_order() {
    let comp = maps(ok_route()).await;
    let app = spawn("ok", Some(&comp.uri())).await;
    let list = mcp(&app, "tools/list", json!({})).await;
    assert!(list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "library_along"));

    let (text, is_err) = along(
        &app,
        json!({"points": ["Zagreb", "Karlovac"], "settings": {"motorway": "forbid"}}),
    )
    .await;
    assert!(!is_err, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], SUMMARY);
    let z = lines.iter().position(|l| l.contains("Zagreb")).unwrap();
    let k = lines.iter().position(|l| l.contains("Karlovac")).unwrap();
    assert!(z < k, "{text}");
    assert!(
        lines[k].starts_with("4") && lines[k].contains(" km — Karlovac"),
        "{text}"
    );
    assert!(!text.contains("Split"), "{text}");
    assert!(!text.contains("[15."), "no line for the model: {text}");

    // The core asked for the line and passed the route arguments through.
    let calls: Vec<Value> = comp
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap())
        .filter(|b| b["method"] == "tools/call")
        .collect();
    assert_eq!(calls.len(), 1);
    let a = &calls[0]["params"]["arguments"];
    assert_eq!(a["geometry"], json!(true));
    assert_eq!(a["points"], json!(["Zagreb", "Karlovac"]));
    assert_eq!(a["settings"], json!({"motorway": "forbid"}));
}

/// `report: true` adds the chokepoints of `maps_route` (one route tool for the navigator).
#[tokio::test]
async fn report_adds_chokepoints() {
    let comp = maps(ok_route()).await;
    let report = format!(
        "{SUMMARY}\n- bridge Drežnik (45.5146, 15.5487), 2477 m; way around: +5 km, +13 min"
    );
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/call",
            "params": {"name": "route", "arguments": {"report": true}}})))
        .respond_with(rpc(
            json!({"content": [{"type": "text", "text": report}], "isError": false}),
        ))
        .with_priority(1)
        .mount(&comp)
        .await;
    let app = spawn("report", Some(&comp.uri())).await;
    let (text, is_err) = along(
        &app,
        json!({"points": ["Zagreb", "Karlovac"], "report": true}),
    )
    .await;
    assert!(!is_err, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], SUMMARY);
    assert!(lines[1].contains("Drežnik"), "{text}");
    assert_eq!(text.matches(SUMMARY).count(), 1, "{text}");
    assert!(text.contains(" km — Karlovac"), "{text}");
}

#[tokio::test]
async fn no_maps_component_is_a_clear_error() {
    let app = spawn("nomaps", None).await;
    let (text, is_err) = along(&app, json!({"points": ["Zagreb", "Karlovac"]})).await;
    assert!(is_err);
    assert!(text.contains("maps"), "{text}");
}

#[tokio::test]
async fn component_error_passes_through() {
    let comp = maps(json!({"content": [{"type": "text",
        "text": "routing layer is not downloaded"}], "isError": true}))
    .await;
    let app = spawn("err", Some(&comp.uri())).await;
    let (text, is_err) = along(&app, json!({"points": ["Zagreb", "Karlovac"]})).await;
    assert!(is_err);
    assert!(text.contains("routing layer is not downloaded"), "{text}");
}

#[tokio::test]
async fn needs_two_points() {
    let comp = maps(ok_route()).await;
    let app = spawn("pts", Some(&comp.uri())).await;
    let (text, is_err) = along(&app, json!({"points": ["Zagreb"]})).await;
    assert!(is_err, "{text}");
}
