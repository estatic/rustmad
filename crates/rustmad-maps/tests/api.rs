mod common;
use common::serve;
use serde_json::{json, Value};

#[tokio::test]
async fn catalog_tree_from_stored_catalog() {
    let s = serve(false).await;
    let v: Value = s.get("/api/catalog").await.json().await.unwrap();
    assert_eq!(v["regions_total"], 3);
    assert_eq!(v["tree"][0]["id"], "europe");
}

#[tokio::test]
async fn estimate_returns_bytes_and_free() {
    let s = serve(false).await;
    let r = s
        .send(
            "POST",
            "/api/estimate",
            json!({"regions": ["europe"], "max_zoom": 12}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert!(v["bytes"].as_u64().unwrap() > 1_000_000);
    assert!(v["free"].as_u64().unwrap() > 0);
    assert_eq!(v["regions"], json!(["liechtenstein", "monaco"]));
}

#[tokio::test]
async fn selection_roundtrip_and_validation() {
    let s = serve(false).await;
    let bad = s
        .send(
            "PUT",
            "/api/selection",
            json!({"regions": ["monaco"], "max_zoom": 15}),
        )
        .await;
    assert_eq!(bad.status(), 400);
    let ok = s
        .send(
            "PUT",
            "/api/selection",
            json!({"regions": ["monaco"], "max_zoom": 12}),
        )
        .await;
    assert_eq!(ok.status(), 200);
    let v: Value = s.get("/api/selection").await.json().await.unwrap();
    assert_eq!(
        v,
        json!({"regions": ["monaco"], "max_zoom": 12, "routing": false, "sea": false})
    );
}

#[tokio::test]
async fn download_without_confirm_400() {
    let s = serve(false).await;
    s.send(
        "PUT",
        "/api/selection",
        json!({"regions": ["monaco"], "max_zoom": 12}),
    )
    .await;
    let r = s.send("POST", "/api/download", json!({})).await;
    assert_eq!(r.status(), 400);
    let r = s
        .send("POST", "/api/download", json!({"confirm": false}))
        .await;
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn selection_during_job_adds_zoom_change_409() {
    let s = serve(true).await;
    s.send(
        "PUT",
        "/api/selection",
        json!({"regions": ["monaco"], "max_zoom": 12}),
    )
    .await;
    let r = s
        .send("POST", "/api/download", json!({"confirm": true}))
        .await;
    assert_eq!(r.status(), 202);
    let add = s
        .send(
            "PUT",
            "/api/selection",
            json!({"regions": ["monaco", "liechtenstein"], "max_zoom": 12}),
        )
        .await;
    assert_eq!(add.status(), 200);
    let again = s
        .send("POST", "/api/download", json!({"confirm": true}))
        .await;
    assert_eq!(again.status(), 202);
    let ids: Vec<String> = s
        .state
        .jobs
        .snapshot()
        .regions
        .iter()
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(ids, ["monaco", "liechtenstein"]);
    s.send(
        "PUT",
        "/api/selection",
        json!({"regions": ["monaco"], "max_zoom": 13}),
    )
    .await;
    let zoom = s
        .send("POST", "/api/download", json!({"confirm": true}))
        .await;
    assert_eq!(zoom.status(), 409);
}

#[tokio::test]
async fn state_has_progress_fields() {
    let s = serve(false).await;
    let v: Value = s.get("/api/state").await.json().await.unwrap();
    assert_eq!(v["state"], "idle");
    for k in [
        "regions_done",
        "regions_total",
        "bytes_done",
        "bytes_total",
        "percent",
        "eta_secs",
    ] {
        assert!(v["progress"].get(k).is_some(), "missing {k}: {v}");
    }
}

#[tokio::test]
async fn resume_without_job_400() {
    let s = serve(false).await;
    assert_eq!(s.send("POST", "/api/resume", json!({})).await.status(), 400);
}
