mod common;
use common::serve;
use rustmad_maps::graph::{build, Elem};
use rustmad_maps::route::Router;
use serde_json::{json, Value};
use std::sync::Arc;

fn small_graph() -> rustmad_maps::graph::RoadGraph {
    let w = |id: i64, refs: &[i64], hw: &str| Elem::Way {
        id,
        refs: refs.to_vec(),
        tags: vec![("highway".into(), hw.into())],
    };
    let nodes = [
        Elem::Node {
            id: 1,
            lat: 45.0,
            lon: 15.0,
            tags: vec![],
        },
        Elem::Node {
            id: 2,
            lat: 45.0,
            lon: 15.02,
            tags: vec![],
        },
        Elem::Node {
            id: 3,
            lat: 47.0,
            lon: 15.0,
            tags: vec![],
        },
        Elem::Node {
            id: 4,
            lat: 47.0,
            lon: 15.01,
            tags: vec![],
        },
    ];
    let ways = [w(1, &[1, 2], "primary"), w(2, &[3, 4], "residential")];
    build(
        |f| ways.iter().cloned().for_each(&mut *f),
        |f| nodes.iter().cloned().for_each(&mut *f),
        &|_| {},
    )
}

fn with_router(s: &common::Svc) {
    *s.state.jobs.router().write().unwrap() = Some(Arc::new(Router::new(small_graph(), None).0));
}

#[tokio::test]
async fn route_api_not_ready_503() {
    let s = serve(false).await;
    let r = s
        .send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]]}),
        )
        .await;
    assert_eq!(r.status(), 503);
}

#[tokio::test]
async fn route_api_errors_map_to_codes() {
    let s = serve(false).await;
    with_router(&s);
    let far = s
        .send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], [20.0, 50.0]]}),
        )
        .await;
    assert_eq!(far.status(), 400);
    let v: Value = far.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().contains("point 1"), "{v}");
    let none = s
        .send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], [15.0, 47.0]]}),
        )
        .await;
    assert_eq!(none.status(), 404);
    let one = s
        .send("POST", "/api/route", json!({"points": [[15.0, 45.0]]}))
        .await;
    assert_eq!(one.status(), 400);
    let bad = s.send("POST", "/api/route", json!({"points": "x"})).await;
    assert_eq!(bad.status(), 400);
}

#[tokio::test]
async fn route_api_returns_geojson() {
    let s = serve(false).await;
    with_router(&s);
    let r = s
        .send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]], "settings": {"motorway": "forbid"}}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["geometry"]["type"], "LineString");
    assert_eq!(v["geometry"]["coordinates"].as_array().unwrap().len(), 2);
    assert!(v["length_m"].as_u64().unwrap() > 1000);
    assert!(v["time_s"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn stored_graph_loaded_on_start() {
    let s = serve(false).await;
    let g = small_graph();
    let (_, order) = Router::new(g.clone(), None);
    rustmad_maps::graph::save(&g, &order, &s.dir).unwrap();
    let cfg = rustmad_maps::config::Config::load(&s.dir.join("maps.toml")).unwrap();
    let st = rustmad_maps::AppState::new(cfg);
    for _ in 0..100 {
        if st.router().is_some() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("graph not loaded");
}

#[tokio::test]
async fn mcp_route_is_read_only_and_short() {
    let s = serve(false).await;
    with_router(&s);
    let list = s.mcp("tools/list", json!({})).await;
    let t = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "route")
        .unwrap()
        .clone();
    assert_eq!(t["annotations"]["readOnlyHint"], json!(true));
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "route", "arguments": {"points": [[15.0, 45.0], [15.02, 45.0]]}}),
        )
        .await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("km") && text.lines().count() <= 3, "{text}");
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "route", "arguments": {"points": [[15.0, 45.0], [20.0, 50.0]]}}),
        )
        .await;
    assert_eq!(r["result"]["isError"], json!(true));
}

#[tokio::test]
async fn route_api_caps_points() {
    let s = serve(false).await;
    with_router(&s);
    let pts: Vec<[f64; 2]> = vec![[15.0, 45.0]; 26];
    let r = s.send("POST", "/api/route", json!({ "points": pts })).await;
    assert_eq!(r.status(), 400);
    let list = s.mcp("tools/list", json!({})).await;
    let t = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "route")
        .unwrap()
        .clone();
    assert_eq!(
        t["inputSchema"]["properties"]["points"]["maxItems"],
        json!(25)
    );
}
