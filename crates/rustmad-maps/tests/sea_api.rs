mod common;
use common::{serve, Svc};
use rustmad_maps::sea::{SeaData, SeaKind, SeaObject};
use serde_json::{json, Value};
use std::sync::Arc;

fn obj(kind: SeaKind, lat: f64, lon: f64, name: &str, light: Option<&str>) -> SeaObject {
    SeaObject {
        kind,
        lat,
        lon,
        name: Some(name.into()),
        light: light.map(Into::into),
        osm: 1,
    }
}

fn give_sea(s: &Svc) {
    let d = SeaData::new(
        vec![
            obj(SeaKind::Marina, 43.18, 16.68, "Marina Vrboska", None),
            obj(SeaKind::Light, 43.20, 16.70, "Rt Križ", Some("Fl R 3s")),
        ],
        Vec::new(),
    );
    *s.state.jobs.sea().write().unwrap() = Some(Arc::new(d));
}

fn text(v: &Value) -> String {
    v["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn check_without_sea_data_is_409() {
    let s = serve(false).await;
    let r = s
        .send(
            "POST",
            "/api/sea/check",
            json!({"points": [[16.5, 43.0], [16.5, 43.1]], "draft_m": 1.8}),
        )
        .await;
    assert_eq!(r.status(), 409);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "sea data not downloaded (tick Sea in Regions)");
}

#[tokio::test]
async fn check_with_no_depth_grids_warns() {
    let s = serve(false).await;
    give_sea(&s);
    let r = s
        .send(
            "POST",
            "/api/sea/check",
            json!({"points": [[16.5, 43.0], "Marina Vrboska"], "profile": "experienced", "draft_m": 1.2}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    let leg = &v["legs"][0];
    assert_eq!(leg["status"], "warn");
    assert_eq!(
        leg["to"],
        json!([16.68, 43.18]),
        "a name resolves to the sea place"
    );
    assert_eq!(leg["warnings"][0]["kind"], "nodata");
    assert_eq!(v["boat"]["margin_m"], 0.5);
    assert_eq!(v["boat"]["draft_m"], 1.2);
    assert!(v["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x.as_str().unwrap().contains("OpenStreetMap")));
}

#[tokio::test]
async fn check_rejects_bad_input() {
    let s = serve(false).await;
    give_sea(&s);
    for body in [
        json!({"points": [[16.5, 43.0]], "draft_m": 1.8}),
        json!({"points": [[16.5, 43.0], [16.5, 43.1]], "draft_m": -1.0}),
        json!({"points": [[16.5, 43.0], "Nowhere at all"], "draft_m": 1.8}),
    ] {
        let r = s.send("POST", "/api/sea/check", body.clone()).await;
        assert_eq!(r.status(), 400, "{body}");
    }
}

#[tokio::test]
async fn places_by_name_and_near() {
    let s = serve(false).await;
    let r = s.get("/api/sea/places?q=vrboska").await;
    assert_eq!(r.status(), 409);
    give_sea(&s);
    let v: Value = s
        .get("/api/sea/places?q=vrboska")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v[0]["name"], "Marina Vrboska");
    assert_eq!(v[0]["kind"], "marina");
    let v: Value = s
        .get("/api/sea/places?near=16.70,43.20&kind=light&limit=5")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["light"], "Fl R 3s");
    assert_eq!(s.get("/api/sea/places").await.status(), 400);
}

#[tokio::test]
async fn mcp_tools_answer_in_short_text() {
    let s = serve(false).await;
    give_sea(&s);
    let t = text(
        &s.mcp(
            "tools/call",
            json!({"name": "sea_check", "arguments": {"points": [[16.5, 43.0], [16.5, 43.1]], "draft_m": 1.8}}),
        )
        .await,
    );
    assert!(t.contains("°T"), "{t}");
    assert!(t.contains("°M"), "{t}");
    assert!(t.contains("NM"), "{t}");
    assert!(t.contains("no depth data"), "{t}");
    assert!(t.contains("WARN"), "{t}");
    let p = text(
        &s.mcp(
            "tools/call",
            json!({"name": "sea_places", "arguments": {"query": "kriz"}}),
        )
        .await,
    );
    assert!(
        p.contains("Rt Križ") && p.contains("light") && p.contains("Fl R 3s"),
        "{p}"
    );
}

#[tokio::test]
async fn check_rejects_bad_coordinates_and_long_legs() {
    let s = serve(false).await;
    give_sea(&s);
    for pts in [
        json!([[16.5, 95.0], [16.5, 43.1]]),
        json!([[400.0, 43.0], [16.5, 43.1]]),
    ] {
        let r = s
            .send(
                "POST",
                "/api/sea/check",
                json!({"points": pts, "draft_m": 1.8}),
            )
            .await;
        assert_eq!(r.status(), 400, "{pts}");
    }
    // 1° of latitude is 60 NM: 6° is over the 300 NM leg limit.
    let r = s
        .send(
            "POST",
            "/api/sea/check",
            json!({"points": [[16.5, 37.0], [16.5, 43.1]], "draft_m": 1.8}),
        )
        .await;
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().contains("split"), "{v}");
}
