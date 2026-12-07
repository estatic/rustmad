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
    let v: Value = none.json().await.unwrap();
    assert_eq!(v["code"], "not_connected", "{v}");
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
async fn stored_graph_over_the_limit_not_loaded() {
    let s = serve(false).await;
    let g = small_graph();
    let (_, order) = Router::new(g.clone(), None);
    rustmad_maps::graph::save(&g, &order, &s.dir).unwrap();
    let mut cfg = rustmad_maps::config::Config::load(&s.dir.join("maps.toml")).unwrap();
    cfg.graph_memory_gb = Some(1e-9);
    let st = rustmad_maps::AppState::new(cfg);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        st.router().is_none(),
        "a graph over the limit stays unloaded"
    );
}

/// Hidden flag for the core (`library_along`): JSON with the line; not in the schema,
/// so the model does not ask for a long answer.
#[tokio::test]
async fn mcp_route_geometry_flag_for_the_core() {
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
    assert!(t["inputSchema"]["properties"].get("geometry").is_none());
    let pts = json!([[15.0, 45.0], [15.02, 45.0]]);
    let plain = s
        .mcp(
            "tools/call",
            json!({"name": "route", "arguments": {"points": pts}}),
        )
        .await;
    let plain = plain["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "route", "arguments": {"points": pts, "geometry": true}}),
        )
        .await;
    let v: Value =
        serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v["summary"].as_str(), Some(plain.as_str()));
    assert_eq!(v["geometry"].as_array().unwrap().len(), 2);
    assert_eq!(v["geometry"][0], json!([15.0, 45.0]));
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

#[tokio::test]
async fn blockages_add_list_delete() {
    let s = serve(false).await;
    with_router(&s);
    let bad = s
        .send(
            "POST",
            "/api/blockages",
            json!({"lat": 45.0, "lon": 15.01, "radius_m": 50, "label": "x"}),
        )
        .await;
    assert_eq!(bad.status(), 400);
    let r = s
        .send(
            "POST",
            "/api/blockages",
            json!({"lat": 45.0, "lon": 15.02, "radius_m": 300, "label": "bridge down"}),
        )
        .await;
    assert_eq!(r.status(), 201);
    let b: Value = r.json().await.unwrap();
    let id = b["id"].as_str().unwrap().to_string();
    let list: Value = s.get("/api/blockages").await.json().await.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    // The finish is inside the blockage now.
    let route = s
        .send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]]}),
        )
        .await;
    assert_eq!(route.status(), 404);
    let v: Value = route.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().contains("bridge down"), "{v}");
    assert_eq!(
        s.send("DELETE", &format!("/api/blockages/{id}"), json!({}))
            .await
            .status(),
        204
    );
    assert_eq!(
        s.send("DELETE", &format!("/api/blockages/{id}"), json!({}))
            .await
            .status(),
        404
    );
    assert_eq!(
        s.send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]]})
        )
        .await
        .status(),
        200
    );
    assert!(s.dir.join("blockages.json").exists());
}

#[tokio::test]
async fn report_api() {
    let s = serve(false).await;
    assert_eq!(
        s.send(
            "POST",
            "/api/route/report",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]]})
        )
        .await
        .status(),
        503
    );
    with_router(&s);
    let r = s
        .send(
            "POST",
            "/api/route/report",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]]}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["route"]["geometry"]["type"], "LineString");
    assert!(v["chokepoints"].is_array());
}

#[tokio::test]
async fn mcp_blockage_tools() {
    let s = serve(false).await;
    with_router(&s);
    let list = s.mcp("tools/list", json!({})).await;
    let hint = |n: &str| {
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == n)
            .unwrap_or_else(|| panic!("no {n}"))["annotations"]["readOnlyHint"]
            .clone()
    };
    assert_eq!(hint("blockages"), json!(true));
    assert_eq!(hint("block_add"), json!(false));
    assert_eq!(hint("block_remove"), json!(false));
    let add = s.mcp("tools/call", json!({"name": "block_add", "arguments": {"lat": 45.0, "lon": 15.01, "radius_m": 200, "label": "flood"}})).await;
    assert_eq!(add["result"]["isError"], json!(false), "{add}");
    let text = s
        .mcp("tools/call", json!({"name": "blockages", "arguments": {}}))
        .await["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text.contains("flood"), "{text}");
    let rep = s.mcp("tools/call", json!({"name": "route", "arguments": {"points": [[15.0, 45.0], [15.0, 47.0]], "report": true}})).await;
    assert_eq!(
        rep["result"]["isError"],
        json!(true),
        "unreachable stays an error"
    );
}

#[tokio::test]
async fn sheet_api_with_pages() {
    let s = serve(false).await;
    let req = json!({"points": [[15.0, 45.0], [15.02, 45.0]], "scale": 50000});
    assert_eq!(
        s.send("POST", "/api/route/sheet", req.clone())
            .await
            .status(),
        503
    );
    with_router(&s);
    let bad = s
        .send(
            "POST",
            "/api/route/sheet",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]], "scale": 1234}),
        )
        .await;
    assert_eq!(bad.status(), 400);
    let r = s.send("POST", "/api/route/sheet", req).await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert!(!v["sheet"]["legs"].as_array().unwrap().is_empty(), "{v}");
    assert_eq!(v["sheet"]["route"]["geometry"]["type"], "LineString");
    assert!(!v["pages"].as_array().unwrap().is_empty());
    assert!(v["pages"][0]["mgrs_sw"]
        .as_str()
        .unwrap()
        .starts_with("33T"));
}

#[tokio::test]
async fn grid_api() {
    let s = serve(false).await;
    let ok = s
        .get("/public/grid?bbox=15.8,45.7,16.2,45.95&step=10000")
        .await;
    assert_eq!(ok.status(), 200);
    let v: Value = ok.json().await.unwrap();
    assert_eq!(v["type"], "FeatureCollection");
    assert_eq!(
        s.get("/public/grid?bbox=10,40,20,50&step=1000")
            .await
            .status(),
        400
    );
    assert_eq!(s.get("/public/grid?bbox=x&step=1000").await.status(), 400);
}

fn with_places(s: &common::Svc) {
    let w = |id: i64, refs: &[i64]| Elem::Way {
        id,
        refs: refs.to_vec(),
        tags: vec![("highway".into(), "primary".into())],
    };
    let place = |id: i64, lat: f64, lon: f64, name: &str, ru: &str, pop: &str| Elem::Node {
        id,
        lat,
        lon,
        tags: vec![
            ("place".into(), "town".into()),
            ("name".into(), name.into()),
            ("name:ru".into(), ru.into()),
            ("population".into(), pop.into()),
        ],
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
        place(10, 45.0005, 15.0, "Westtown", "Вестаун", "5000"),
        place(11, 45.0005, 15.02, "Easttown", "Истаун", "100000"),
    ];
    let ways = [w(1, &[1, 2])];
    let g = build(
        |f| ways.iter().cloned().for_each(&mut *f),
        |f| nodes.iter().cloned().for_each(&mut *f),
        &|_| {},
    );
    *s.state.jobs.router().write().unwrap() = Some(Arc::new(Router::new(g, None).0));
}

#[tokio::test]
async fn route_by_place_names() {
    let s = serve(false).await;
    with_places(&s);
    let r = s
        .send(
            "POST",
            "/api/route",
            json!({"points": ["Westtown", "истаун"]}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let mixed = s
        .send(
            "POST",
            "/api/route",
            json!({"points": [[15.0, 45.0], "Easttown"]}),
        )
        .await;
    assert_eq!(mixed.status(), 200);
    let unknown = s
        .send(
            "POST",
            "/api/route",
            json!({"points": ["Westtown", "Atlantis"]}),
        )
        .await;
    assert_eq!(unknown.status(), 400);
    let v: Value = unknown.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().contains("Atlantis"), "{v}");
}

#[tokio::test]
async fn places_api_and_mcp() {
    let s = serve(false).await;
    assert_eq!(s.get("/api/places?q=west").await.status(), 503);
    with_places(&s);
    let v: Value = s
        .get("/api/places?q=west&limit=5")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v[0]["name"], "Westtown");
    assert_eq!(
        s.get("/api/places?q=&limit=5")
            .await
            .json::<Value>()
            .await
            .unwrap(),
        json!([])
    );
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "find_place", "arguments": {"query": "вестаун"}}),
        )
        .await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("Westtown") && text.contains("45.0005"),
        "{text}"
    );
    let route = s
        .mcp(
            "tools/call",
            json!({"name": "route", "arguments": {"points": ["Westtown", "Easttown"]}}),
        )
        .await;
    assert_eq!(route["result"]["isError"], json!(false), "{route}");
}

#[tokio::test]
async fn route_error_names_the_point() {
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
    assert_eq!(v["point"], json!(1), "{v}");
}

#[tokio::test]
async fn people_zones_in_bbox() {
    let s = serve(false).await;
    with_places(&s);
    let r = s.get("/api/people?bbox=14.9,44.9,15.1,45.1").await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    let a = v.as_array().unwrap();
    assert_eq!(a.len(), 2, "{v}");
    assert_eq!(a[0]["name"], "Easttown");
    assert_eq!(a[0]["population"], 100000);
    let want = rustmad_maps::route::zone_radius_m(100000);
    assert!((a[0]["radius_m"].as_f64().unwrap() - want).abs() < 1e-6);
    assert!(a[0]["lon"].is_number() && a[0]["lat"].is_number());
    let none: Value = s
        .get("/api/people?bbox=10,40,11,41")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(none, json!([]));
}

#[tokio::test]
async fn people_bad_bbox_and_not_ready() {
    let s = serve(false).await;
    assert_eq!(s.get("/api/people?bbox=10,40,11,41").await.status(), 503);
    with_places(&s);
    for q in [
        "1,2,3",
        "20,40,10,50",
        "10,50,20,40",
        "a,b,c,d",
        "10,40,200,50",
        "",
    ] {
        let r = s.get(&format!("/api/people?bbox={q}")).await;
        assert_eq!(r.status(), 400, "bbox={q}");
    }
    assert_eq!(s.get("/api/people").await.status(), 400);
}

#[tokio::test]
async fn report_has_analysis() {
    let s = serve(false).await;
    with_router(&s);
    let v: Value = s
        .send(
            "POST",
            "/api/route/report",
            json!({"points": [[15.0, 45.0], [15.02, 45.0]]}),
        )
        .await
        .json()
        .await
        .unwrap();
    assert!(
        v["analysis"]["totals"]["length_km"].as_f64().unwrap() > 0.0,
        "{v}"
    );
    assert!(!v["analysis"]["stretches"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn route_report_text_and_json() {
    let s = serve(false).await;
    with_router(&s);
    let list = s.mcp("tools/list", json!({})).await;
    let t = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "route_report")
        .expect("route_report listed")
        .clone();
    assert_eq!(t["annotations"]["readOnlyHint"], json!(true));
    let args = json!({"points": [[15.0, 45.0], [15.02, 45.0]], "settings": {"people": "strong"}});
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "route_report", "arguments": args}),
        )
        .await;
    let text = r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text.contains("people-km"), "{text}");
    assert!(text.len() <= 4096);
    let mut a = args.clone();
    a["json"] = json!(true);
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "route_report", "arguments": a}),
        )
        .await;
    let j: Value =
        serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(j["totals"]["length_km"].as_f64().unwrap() > 0.0, "{j}");
}

#[tokio::test]
async fn route_report_judge_settings_parsed() {
    let s = serve(false).await;
    with_router(&s);
    let call = |judge: Value| {
        json!({"name": "route_report", "arguments": {"points": [[15.0, 45.0], [15.02, 45.0]],
            "judge_settings": judge, "json": true}})
    };
    let bad = s
        .mcp("tools/call", call(json!({"motorway": "bogus"})))
        .await;
    assert_eq!(bad["result"]["isError"], json!(true), "{bad}");
    let ok = s.mcp("tools/call", call(json!({"people": "strong"}))).await;
    assert_eq!(ok["result"]["isError"], json!(false), "{ok}");
}

#[tokio::test]
async fn route_alternatives_json() {
    let s = serve(false).await;
    with_router(&s);
    let list = s.mcp("tools/list", json!({})).await;
    let t = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "route_alternatives")
        .expect("route_alternatives listed")
        .clone();
    assert_eq!(t["annotations"]["readOnlyHint"], json!(true));
    let r = s
        .mcp(
            "tools/call",
            json!({"name": "route_alternatives", "arguments": {
                "points": [[15.0, 45.0], [15.02, 45.0]], "settings": {"people": "strong"}, "json": true}}),
        )
        .await;
    let j: Value =
        serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(j["candidates"].is_array(), "{j}");
}
