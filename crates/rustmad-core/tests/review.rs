//! `POST /maps/review`: the reviewer agent proposes, core re-measures and judges.
use rustmad_core::chat::ChatClient;
use rustmad_core::components::bus::Components;
use rustmad_core::components::registry::{Registry, Status};
use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::review::{compare, parse_choice, Verdict, WHY_MEASURED};
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

mod common;
use common::fake_zeroclaw::{FakeZeroclaw, Reply};

fn totals(violations: u32, people_km: f64, chokes: u32, time_min: f64) -> serde_json::Value {
    json!({"totals": {"violations": violations, "violation_km": violations as f64, "people_km": people_km,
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
        "km_by_class": {"minor": 5.0}, "chokepoints": {}, "violations": violations,
        "violation_km": violations as f64},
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
             "annotations": {"readOnlyHint": true}},
            {"name": "route_alternatives", "description": "Alt", "inputSchema": {"type": "object"},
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

/// `route_alternatives` answers these candidates (label, points, analysis totals).
async fn with_candidates(s: &MockServer, c: Vec<(Value, u32, f64)>) {
    let list: Vec<Value> = c
        .into_iter()
        .enumerate()
        .map(|(i, (points, v, pk))| {
            let a: Value =
                serde_json::from_str(analysis(v, pk)["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            json!({"label": format!("cand {}", i + 1), "points": points, "analysis": a})
        })
        .collect();
    let text = json!({"candidates": list}).to_string();
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(
            json!({"method": "tools/call", "params": {"name": "route_alternatives"}}),
        ))
        .respond_with(rpc(
            json!({"content": [{"type": "text", "text": text}], "isError": false}),
        ))
        .mount(s)
        .await;
}

async fn app(name: &str, zc: Option<&FakeZeroclaw>, maps_base: &str) -> String {
    app_t(name, zc, maps_base, None).await
}

async fn app_t(
    name: &str,
    zc: Option<&FakeZeroclaw>,
    maps_base: &str,
    timeout: Option<std::time::Duration>,
) -> String {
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
    if let Some(t) = timeout {
        state = state.with_review_timeout(t);
    }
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

#[test]
fn choice_parsed_and_range_checked() {
    let (c, why) = parse_choice(
        "Take 2.\n```json\n{\"choice\": 2, \"why\": [\"round the town\"]}\n```",
        3,
    )
    .unwrap();
    assert_eq!(c, Some(2));
    assert_eq!(why, vec!["round the town".to_string()]);
    assert_eq!(
        parse_choice("{\"choice\": null, \"why\": []}", 3)
            .unwrap()
            .0,
        None
    );
    assert!(parse_choice("{\"choice\": 4, \"why\": []}", 3).is_err());
    assert!(parse_choice("no json", 3).is_err());
}

const C1: [[f64; 2]; 3] = [[15.0, 45.0], [15.015, 45.04], [15.03, 45.0]];
const C2: [[f64; 2]; 3] = [[15.0, 45.0], [15.015, 44.96], [15.03, 45.0]];

#[tokio::test]
async fn unchanged_without_violations_skips_llm() {
    let m = maps(vec![(json!(OLD), analysis(0, 0.5))]).await;
    let zc = FakeZeroclaw::start(agent("x")).await;
    let a = app("unchanged", Some(&zc), &m.uri()).await;
    let (s, v) = review(
        &a,
        Some(OPS),
        json!({"points": OLD, "settings": {"people": "strong"}}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "unchanged");
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn no_better_candidate_skips_llm() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C1), 3, 12.0)]).await;
    let zc = FakeZeroclaw::start(agent("x")).await;
    let a = app("nobetter", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "no_better_found");
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn llm_choice_picks_candidate() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C1), 0, 1.0), (json!(C2), 1, 3.0)]).await;
    let zc = FakeZeroclaw::start(agent(
        "```json\n{\"choice\": 2, \"why\": [\"south fits the wish\"]}\n```",
    ))
    .await;
    let a = app("choice", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "better");
    assert_eq!(
        v["proposal"]["points"],
        json!(C2),
        "candidates are sorted best first: C1, C2"
    );
    assert_eq!(
        v["new"]["totals"]["violations"], 1,
        "numbers come from maps"
    );
    assert_eq!(v["proposal"]["settings"], json!({"people": "strong"}));
    assert_eq!(v["why"][0], "south fits the wish");
    assert_eq!(zc.seen().len(), 1);
    assert_eq!(zc.seen()[0].agent.as_deref(), Some("reviewer"));
}

#[tokio::test]
async fn llm_failure_falls_back_to_best() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C2), 1, 3.0), (json!(C1), 0, 1.0)]).await;
    let zc = FakeZeroclaw::start(agent("I like the second one.")).await;
    let a = app("fallback", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "better");
    assert_eq!(
        v["proposal"]["points"],
        json!(C1),
        "the best by measurement"
    );
    assert_eq!(v["why"][0], WHY_MEASURED);
    assert_eq!(zc.seen().len(), 2, "one retry");
}

#[tokio::test]
async fn choice_out_of_range_retries_then_falls_back() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C1), 0, 1.0)]).await;
    let zc = FakeZeroclaw::start(agent("{\"choice\": 3, \"why\": []}")).await;
    let a = app("range", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["proposal"]["points"], json!(C1));
    assert_eq!(zc.seen().len(), 2);
}

#[tokio::test]
async fn null_choice_is_no_better_found_with_why() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C1), 0, 1.0)]).await;
    let zc = FakeZeroclaw::start(agent(
        "{\"choice\": null, \"why\": [\"none goes through Milna\"]}",
    ))
    .await;
    let a = app("null", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "no_better_found");
    assert_eq!(v["why"][0], "none goes through Milna");
}

#[tokio::test]
async fn no_review_agent_falls_back_to_best() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C1), 0, 1.0)]).await;
    let a = app("noagent", None, &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "better");
    assert_eq!(v["why"][0], WHY_MEASURED);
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

fn vk(violation_km: f64, violations: u32, people_km: f64) -> Value {
    json!({"totals": {"violation_km": violation_km, "violations": violations,
        "people_km": people_km, "chokepoints": {}, "time_min": 60.0}})
}

/// Live finding: a via point splits stretches, so their count rises even when the detour
/// leaves people behind. Kilometres of violating stretches decide first.
#[test]
fn compare_by_violation_km_not_count() {
    assert_eq!(
        compare(&vk(10.0, 2, 9.0), &vk(8.0, 5, 9.5)),
        Verdict::Better
    );
    assert_eq!(
        compare(&vk(10.0, 2, 9.0), &vk(12.0, 1, 1.0)),
        Verdict::NotBetter
    );
    assert_eq!(
        compare(&vk(10.0, 2, 9.0), &vk(9.95, 9, 8.0)),
        Verdict::Better,
        "within 1 %: people-km decides"
    );
}

// --- Second review fixes ---

#[test]
fn choice_key_required_and_outer_object_wins() {
    assert!(
        parse_choice("{\"why\": [\"x\"]}", 3).is_err(),
        "a missing choice is not a veto"
    );
    assert!(parse_choice("{\"answer\": 2}", 3).is_err());
    let (c, _) =
        parse_choice("{\"choice\": 1, \"why\": [\"a\"], \"note\": {\"k\": 1}}", 3).unwrap();
    assert_eq!(c, Some(1));
}

/// A candidate with its own totals (and chokepoints).
async fn with_raw_candidates(s: &MockServer, c: Vec<Value>) {
    let text = json!({"candidates": c}).to_string();
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(
            json!({"method": "tools/call", "params": {"name": "route_alternatives"}}),
        ))
        .respond_with(rpc(
            json!({"content": [{"type": "text", "text": text}], "isError": false}),
        ))
        .mount(s)
        .await;
}

fn cand(points: Value, vkm: f64, time_min: f64, border: u32) -> Value {
    json!({"label": "c", "points": points, "analysis": {"totals": {
        "time_min": time_min, "length_km": 5.0, "people_km": 1.0, "km_by_class": {},
        "chokepoints": {"border": border}, "violations": 1, "violation_km": vkm},
        "towns": [], "stretches": [], "chokepoints": []}})
}

#[tokio::test]
async fn slow_llm_falls_back_within_deadline() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    with_candidates(&m, vec![(json!(C1), 0, 1.0)]).await;
    let zc = FakeZeroclaw::start(Reply::Hang).await;
    let a = app_t(
        "hang",
        Some(&zc),
        &m.uri(),
        Some(std::time::Duration::from_secs(3)),
    )
    .await;
    let t = std::time::Instant::now();
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert!(
        t.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "better");
    assert_eq!(v["why"][0], WHY_MEASURED);
}

#[tokio::test]
async fn border_or_costly_detours_are_dropped() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    // Old: 10 min, no border. One candidate crosses a border, one takes 50 % longer.
    with_raw_candidates(
        &m,
        vec![cand(json!(C1), 0.5, 10.0, 1), cand(json!(C2), 0.5, 15.0, 0)],
    )
    .await;
    let zc = FakeZeroclaw::start(agent("{\"choice\": 1, \"why\": []}")).await;
    let a = app("costly", Some(&zc), &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["verdict"], "no_better_found", "{v}");
    assert!(zc.seen().is_empty());
}

#[tokio::test]
async fn too_many_points_for_detours_is_said() {
    let m = maps(vec![(json!(OLD), analysis(2, 9.0))]).await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .and(body_partial_json(json!({"method": "tools/call", "params": {"name": "route_alternatives"}})))
        .respond_with(rpc(json!({"content": [{"type": "text", "text": "at most 24 points for detours"}], "isError": true})))
        .mount(&m)
        .await;
    let a = app("toomany", None, &m.uri()).await;
    let (s, v) = review(&a, Some(OPS), body()).await;
    assert_eq!(s, 422, "{v}");
    assert_eq!(v["error"], "at most 24 points for detours");
}
