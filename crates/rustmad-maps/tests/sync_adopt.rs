//! Node sync: the region list another node reads, and adopting region files copied here.

mod common;
use common::serve;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

fn fake_pmtiles(dir: &Path, id: &str, zoom: u8) {
    let mut b = vec![0u8; 127];
    b[..7].copy_from_slice(b"PMTiles");
    b[7] = 3;
    b[101] = zoom;
    std::fs::create_dir_all(dir.join("tiles")).unwrap();
    std::fs::write(dir.join("tiles").join(format!("{id}.pmtiles")), b).unwrap();
}

async fn wait_done(s: &common::Svc) -> serde_json::Value {
    let t = Instant::now();
    loop {
        let v: serde_json::Value = s.get("/api/sync/regions").await.json().await.unwrap();
        if v["running"] == false {
            return v;
        }
        assert!(t.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test]
async fn regions_empty_on_a_new_node() {
    let s = serve(false).await;
    let v: serde_json::Value = s.get("/api/sync/regions").await.json().await.unwrap();
    assert_eq!(v["regions"], json!([]));
    assert_eq!(v["running"], false);
}

#[tokio::test]
async fn adopt_files_then_list_them() {
    let s = serve(false).await;
    fake_pmtiles(&s.dir, "monaco", 14);
    let r = s
        .send(
            "POST",
            "/api/sync/adopt",
            json!({"regions": ["monaco"], "max_zoom": 14, "routing": false, "sea": false}),
        )
        .await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let v = wait_done(&s).await;
    assert_eq!(v["max_zoom"], 14);
    assert_eq!(v["regions"][0]["id"], "monaco");
    assert_eq!(v["regions"][0]["tiles"], "tiles/monaco.pmtiles");
    assert_eq!(v["regions"][0]["pbf"], serde_json::Value::Null);
    // A second region joins the first (union).
    fake_pmtiles(&s.dir, "liechtenstein", 14);
    let r = s
        .send(
            "POST",
            "/api/sync/adopt",
            json!({"regions": ["liechtenstein"], "max_zoom": 14, "routing": false, "sea": false}),
        )
        .await;
    assert_eq!(r.status(), 200);
    let v = wait_done(&s).await;
    let ids: Vec<&str> = v["regions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["liechtenstein", "monaco"]);
}

#[tokio::test]
async fn adopt_refuses_another_zoom_when_regions_exist() {
    let s = serve(false).await;
    fake_pmtiles(&s.dir, "monaco", 14);
    s.send(
        "POST",
        "/api/sync/adopt",
        json!({"regions": ["monaco"], "max_zoom": 14}),
    )
    .await;
    wait_done(&s).await;
    fake_pmtiles(&s.dir, "liechtenstein", 12);
    let r = s
        .send(
            "POST",
            "/api/sync/adopt",
            json!({"regions": ["liechtenstein"], "max_zoom": 12}),
        )
        .await;
    assert_eq!(r.status(), 409);
}

#[tokio::test]
async fn adopt_needs_the_token() {
    let s = serve(false).await;
    let r = common::client()
        .post(format!("{}/api/sync/adopt", s.base))
        .json(&json!({"regions": ["monaco"], "max_zoom": 14}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

const SYNC_TOKEN: &str = "sync-only-token-0123456789abcdef0123456789";

#[tokio::test]
async fn sync_token_opens_only_the_sync_routes() {
    let tf = std::env::temp_dir().join(format!("maps-sync-token-{}", std::process::id()));
    std::fs::write(&tf, format!("{SYNC_TOKEN}\n")).unwrap();
    let s = common::serve_extra(false, &format!("sync_token_file = \"{}\"\n", tf.display())).await;
    let c = common::client();
    let r = c
        .get(format!("{}/api/sync/regions", s.base))
        .bearer_auth(SYNC_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let r = c
        .get(format!("{}/api/state", s.base))
        .bearer_auth(SYNC_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = c
        .get(format!("{}/api/selection", s.base))
        .bearer_auth(SYNC_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // The component token still opens the sync routes.
    assert_eq!(s.get("/api/sync/regions").await.status(), 200);
    let _ = std::fs::remove_file(tf);
}
