//! `POST /maps/review`: the reviewer agent proposes, core re-measures and judges.
use rustmad_core::chat::ChatClient;
use rustmad_core::components::bus::Components;
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::review::{compare, parse_proposal, Verdict};
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

mod common;
use common::fake_zeroclaw::{FakeZeroclaw, Reply};

#[test]
fn proposal_last_block_wins() {
    let a = "First try:\n```json\n{\"points\": [[1.0, 2.0], [3.0, 4.0]], \"why\": [\"a\"]}\n```\nBetter:\n```json\n{\"points\": [[5.0, 6.0], [7.0, 8.0]], \"settings\": {\"people\": \"strong\"}, \"why\": [\"b\"]}\n```";
    let p = parse_proposal(a).unwrap();
    assert_eq!(p.points.unwrap(), vec![[5.0, 6.0], [7.0, 8.0]]);
    assert_eq!(p.settings.unwrap()["people"], "strong");
    assert_eq!(p.why, vec!["b".to_string()]);
}

#[test]
fn proposal_without_fence_and_null_points() {
    let p = parse_proposal("It fits.\n{\"points\": null, \"settings\": null, \"why\": [\"fits\"]}")
        .unwrap();
    assert!(p.points.is_none() && p.settings.is_none());
}

#[test]
fn proposal_rejects_bad_level_and_too_many_points() {
    assert!(parse_proposal(
        "```json\n{\"points\": null, \"settings\": {\"people\": \"never\"}, \"why\": []}\n```"
    )
    .is_err());
    assert!(parse_proposal(
        "```json\n{\"points\": null, \"settings\": {\"speed\": \"strong\"}, \"why\": []}\n```"
    )
    .is_err());
    let many: Vec<[f64; 2]> = (0..26).map(|i| [15.0, 45.0 + i as f64 * 0.01]).collect();
    let a = format!("```json\n{}\n```", json!({"points": many, "why": []}));
    assert!(parse_proposal(&a).is_err());
    assert!(parse_proposal(
        "```json\n{\"points\": [[200.0, 45.0], [15.0, 45.0]], \"why\": []}\n```"
    )
    .is_err());
    assert!(parse_proposal("no json here").is_err());
}

fn totals(violations: u32, people_km: f64, chokes: u32, time_min: f64) -> serde_json::Value {
    json!({"totals": {"violations": violations, "people_km": people_km,
        "chokepoints": {"bridge": chokes}, "time_min": time_min}})
}

#[test]
fn compare_orders_by_violations_then_people_km() {
    assert_eq!(
        compare(&totals(2, 10.0, 0, 60.0), &totals(1, 30.0, 5, 90.0)),
        Verdict::Better
    );
    assert_eq!(
        compare(&totals(1, 10.0, 0, 60.0), &totals(1, 9.95, 0, 60.0)),
        Verdict::NotBetter
    );
    assert_eq!(
        compare(&totals(1, 10.0, 0, 60.0), &totals(1, 8.0, 3, 90.0)),
        Verdict::Better
    );
    assert_eq!(
        compare(&totals(1, 10.0, 2, 60.0), &totals(1, 10.0, 1, 90.0)),
        Verdict::Better
    );
    assert_eq!(
        compare(&totals(1, 10.0, 1, 60.0), &totals(1, 10.0, 1, 55.0)),
        Verdict::Better
    );
}

#[test]
fn worse_proposal_is_not_better() {
    assert_eq!(
        compare(&totals(1, 10.0, 0, 60.0), &totals(2, 1.0, 0, 30.0)),
        Verdict::NotBetter
    );
    assert_eq!(
        compare(&totals(1, 10.0, 0, 60.0), &totals(1, 10.0, 0, 60.0)),
        Verdict::NotBetter
    );
}

// --- HTTP: POST /maps/review ---

const OPS: &str = "ops-secret-token-0123456789abcdef";
const T: &str = "maps-secret-token-0123456789abcdef";
const OLD: [[f64; 2]; 2] = [[15.0, 45.0], [15.03, 45.0]];

fn rpc(result: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": 1, "result": result}))
}

fn analysis(violations: u32, people_km: f64) -> Value {
    let a = json!({"totals": {"time_min": 10.0, "length_km": 5.0, "people_km": people_km,
        "km_by_class": {"minor": 5.0}, "chokepoints": {}, "violations": violations},
        "towns": [], "stretches": [], "chokepoints": []});
    json!({"content": [{"type": "text", "text": a.to_string()}], "isError": false})
}

/// Maps component: `route_report` answers by the points asked.
async fn maps(answers: Vec<(Value, Value)>) -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "initialize"})))
        .respond_with(rpc(
            json!({"protocolVersion": "2024-11-05", "capabilities": {"tools": {}},
            "serverInfo": {"name": "maps", "version": "0.1.0"}}),
        ))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/list"})))
        .respond_with(rpc(json!({"tools": [
            {"name": "route_report", "description": "Report", "inputSchema": {"type": "object"},
             "annotations": {"readOnlyHint": true}}]})))
        .mount(&s)
        .await;
    for (points, answer) in answers {
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(body_partial_json(json!({"method": "tools/call",
                "params": {"name": "route_report", "arguments": {"points": points}}})))
            .respond_with(rpc(answer))
            .mount(&s)
            .await;
    }
    s
}

async fn app(name: &str, zc: Option<&FakeZeroclaw>, maps_base: &str) -> String {
    let d = std::env::temp_dir().join(format!("rustmad-review-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let mut state = AppState::new(Arc::new(search))
        .with_api_token(Some("api-secret".into()))
        .with_ops_token(Some(OPS.into()));
    if let Some(zc) = zc {
        state = state.with_review_chat(Arc::new(ChatClient::new(
            &zc.uri,
            Some("zt".into()),
            "reviewer",
        )));
    }
    let f = d.join("components.toml");
    std::fs::write(
        &f,
        format!("[[component]]\nid = \"maps\"\nbase_url = \"{maps_base}\"\ntoken = \"{T}\"\n"),
    )
    .unwrap();
    let r = Registry::load(&f, &d.join("components.json")).unwrap();
    let manifest = serde_json::to_vec(&json!({"contract": 1, "id": "maps", "name": "Maps",
        "version": "0.1.0", "base_url": maps_base, "health": "/health", "mcp": {"path": "/mcp"}}))
    .unwrap();
    r.accept_manifest("maps", &manifest).unwrap();
    r.set_status("maps", Status::Online);
    let c = Arc::new(Components::new(r));
    c.gateway.refresh(&c.registry.get("maps").unwrap()).await;
    state = state.with_components(c);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    format!("http://{a}")
}

async fn review(app: &str, token: Option<&str>, body: Value) -> (u16, Value) {
    let mut r = reqwest::Client::new()
        .post(format!("{app}/maps/review"))
        .json(&body);
    if let Some(t) = token {
        r = r.bearer_auth(t);
    }
    let r = r.send().await.unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

fn body() -> Value {
    json!({"points": OLD, "settings": {"people": "strong"}, "wish": "away from towns"})
}

fn agent(text: &str) -> Reply {
    Reply::Answer {
        text: text.into(),
        model: "m1".into(),
    }
}

#[tokio::test]
async fn review_better_proposal() {
    let new = json!([[15.0, 45.0], [15.015, 45.03], [15.03, 45.0]]);
    let m = maps(vec![
        (json!(OLD), analysis(2, 9.0)),
        (new.clone(), analysis(0, 1.0)),
    ])
    .await;
    let zc = FakeZeroclaw::start(agent(&format!(
        "Done; people-km 999 → 0.\n```json\n{}\n```",
        json!({"points": new, "settings": null, "why": ["away from Town"]})
    )))
    .await;
    let a = app("better", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "better");
    assert_eq!(v["new"]["totals"]["violations"], 0);
    assert_eq!(
        v["new"]["totals"]["people_km"], 1.0,
        "numbers come from maps, not the model"
    );
    assert_eq!(v["old"]["totals"]["violations"], 2);
    assert_eq!(v["proposal"]["points"], new);
    assert_eq!(v["why"][0], "away from Town");
    assert_eq!(v["model"], "m1");
    let seen = zc.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].agent.as_deref(), Some("reviewer"));
}

#[tokio::test]
async fn null_points_is_unchanged() {
    let m = maps(vec![(json!(OLD), analysis(0, 0.5))]).await;
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"points\": null, \"settings\": null, \"why\": [\"fits\"]}\n```",
    ))
    .await;
    let a = app("null", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "unchanged");
    assert!(v["new"].is_null());
    assert!(v["proposal"].is_null());
}

#[tokio::test]
async fn swapped_coordinates_are_invalid() {
    let m = maps(vec![(json!(OLD), analysis(1, 5.0))]).await;
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"points\": [[45.0, 15.0], [45.0, 15.03]], \"settings\": null, \"why\": [\"x\"]}\n```",
    ))
    .await;
    let a = app("swapped", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "invalid");
    assert!(v["new"].is_null());
}

#[tokio::test]
async fn retry_once_then_502() {
    let m = maps(vec![(json!(OLD), analysis(1, 5.0))]).await;
    let zc = FakeZeroclaw::start(agent("I think the route is fine.")).await;
    let a = app("retry", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 502, "{v}");
    assert_eq!(v["error"], "the reviewer gave no proposal");
    let seen = zc.seen();
    assert_eq!(seen.len(), 2, "one retry");
    assert_eq!(
        seen[0].session_id, seen[1].session_id,
        "the retry is in the same session"
    );
}

#[tokio::test]
async fn no_review_agent_is_503() {
    let m = maps(vec![]).await;
    let a = app("noagent", None, &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 503, "{v}");
    assert_eq!(v["error"], "route review (zeroclaw) is not configured");
}

#[tokio::test]
async fn review_needs_ops_access() {
    let m = maps(vec![]).await;
    let zc = FakeZeroclaw::start(agent("x")).await;
    let a = app("access", Some(&zc), &m.uri()).await;
    let (s, _) = review(&a, None, body()).await;
    assert_eq!(s, 401);
    let (s, _) = review(&a, Some("api-secret"), body()).await;
    assert!(s == 401 || s == 403, "{s}");
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn review_rejects_bad_input() {
    let m = maps(vec![]).await;
    let zc = FakeZeroclaw::start(agent("x")).await;
    let a = app("bad", Some(&zc), &m.uri()).await;
    for b in [
        json!({"points": [[15.0, 45.0]], "settings": {}}),
        json!({"points": OLD, "settings": {"people": "never"}}),
        json!({"points": OLD, "settings": {}, "wish": "x".repeat(301)}),
    ] {
        let (s, v) = review(&a, Some(OPS), b.clone()).await;
        assert_eq!(s, 400, "{b} {v}");
    }
    assert!(zc.seen().is_empty());
}

// --- Final review fixes ---

#[tokio::test]
async fn loosened_settings_are_invalid() {
    let m = maps(vec![(json!(OLD), analysis(3, 9.0))]).await;
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"points\": null, \"settings\": {\"people\": \"allow\"}, \"why\": [\"x\"]}\n```",
    ))
    .await;
    let a = app("loose", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v["verdict"], "invalid",
        "a proposal may not loosen the user's settings"
    );
    assert!(v["new"].is_null());
}

/// The new route is measured with the proposed settings but judged by the user's.
async fn maps_judged(new: Value, judge: Value) -> MockServer {
    let s = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/call",
            "params": {"name": "route_report", "arguments": {"points": new, "judge_settings": judge}}})))
        .respond_with(rpc(analysis(0, 1.0)))
        .mount(&s)
        .await;
    s
}

#[tokio::test]
async fn new_route_is_judged_by_user_settings() {
    let new = json!([[15.0, 45.0], [15.015, 45.03], [15.03, 45.0]]);
    let m = maps_judged(new.clone(), json!({"people": "strong"})).await;
    let zc = FakeZeroclaw::start(agent(&format!(
        "```json\n{}\n```",
        json!({"points": new, "settings": {"motorway": "strong"}, "why": ["x"]})
    )))
    .await;
    let a = app("judged", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "better", "{v}");
}

#[tokio::test]
async fn dropped_via_point_is_invalid() {
    let old = json!([[15.0, 45.0], [15.01, 45.02], [15.03, 45.0]]);
    let m = maps(vec![(old.clone(), analysis(2, 9.0))]).await;
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"points\": [[15.0, 45.0], [15.02, 44.98], [15.03, 45.0]], \"settings\": null, \"why\": [\"x\"]}\n```",
    ))
    .await;
    let a = app("dropped", Some(&zc), &m.uri()).await;
    let (s, v) = review(
        &a,
        Some(OPS),
        json!({"points": old, "settings": {"people": "strong"}}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v["verdict"], "invalid",
        "the user's via point must stay, in order"
    );
}

#[tokio::test]
async fn far_via_point_is_invalid() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    // A [lat, lon] swap in the middle lands far away.
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"points\": [[15.0, 45.0], [45.0, 15.015], [15.03, 45.0]], \"settings\": null, \"why\": [\"x\"]}\n```",
    ))
    .await;
    let a = app("far", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "invalid");
}

#[tokio::test]
async fn null_points_with_violations_is_no_better_found() {
    let m = maps(vec![(json!(OLD), analysis(4, 9.0))]).await;
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"points\": null, \"settings\": null, \"why\": [\"none\"]}\n```",
    ))
    .await;
    let a = app("nobetter", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "no_better_found");
}
