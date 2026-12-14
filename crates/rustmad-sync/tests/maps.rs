mod common;
use common::fake_maps::{self, region, regions, MAPS_TOKEN};
use common::{pair_fixed, serve_with, KEY};
use rustmad_sync::maps::{self, Maps};
use rustmad_sync::peer::Role;
use rustmad_sync::sign::Conn;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The home node: its maps folder holds files of `ids` (tiles, and pbf when `pbf`).
async fn home(list: Value, files: &[(&str, bool)]) -> (Conn, common::Node) {
    let (maps_url, _d) = fake_maps::start(list).await;
    let n = serve_with(
        "home",
        &format!(
            "maps_url = \"{maps_url}\"\nmaps_token = \"{MAPS_TOKEN}\"\n[[kinds]]\nkind = \"maps\"\ndir = \"{{dir}}/maps\"\n"
        ),
    )
    .await;
    let dir = n.dir.path().join("maps");
    for (id, pbf) in files {
        put(&dir, &format!("tiles/{id}.pmtiles"), id);
        if *pbf {
            put(&dir, &format!("pbf/{id}.osm.pbf"), &format!("pbf-{id}"));
        }
    }
    pair_fixed(&n);
    let conn = Conn {
        client: reqwest::Client::new(),
        base: n.base.clone(),
        key: KEY,
        from: Role::Joiner,
        offset: 0,
    };
    (conn, n)
}

fn put(dir: &Path, rel: &str, body: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

async fn local(list: Value) -> (Maps, fake_maps::Shared, PathBuf) {
    let (url, d) = fake_maps::start(list).await;
    let dir = tempfile::tempdir().unwrap().keep();
    (Maps::new(reqwest::Client::new(), &url, MAPS_TOKEN), d, dir)
}

#[tokio::test]
async fn new_regions_copied_and_adopted() {
    let (peer, _n) = home(
        regions(14, true, false, vec![region("monaco", true)]),
        &[("monaco", true)],
    )
    .await;
    let (m, d, dir) = local(regions(14, false, false, vec![])).await;
    let r = maps::sync(&peer, &m, &dir, 0).await.unwrap();
    assert_eq!(r.regions_copied, ["monaco"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("tiles/monaco.pmtiles")).unwrap(),
        "monaco"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("pbf/monaco.osm.pbf")).unwrap(),
        "pbf-monaco"
    );
    assert_eq!(
        d.lock().unwrap().adopted,
        [json!({"regions": ["monaco"], "max_zoom": 14, "routing": true, "sea": false})]
    );
}

#[tokio::test]
async fn regions_held_here_not_copied() {
    let (peer, _n) = home(
        regions(
            14,
            false,
            false,
            vec![region("liechtenstein", false), region("monaco", false)],
        ),
        &[("liechtenstein", false), ("monaco", false)],
    )
    .await;
    let (m, d, dir) = local(regions(14, false, false, vec![region("monaco", false)])).await;
    let r = maps::sync(&peer, &m, &dir, 0).await.unwrap();
    assert_eq!(r.regions_copied, ["liechtenstein"]);
    assert!(!dir.join("tiles/monaco.pmtiles").exists());
    assert_eq!(
        d.lock().unwrap().adopted[0]["regions"],
        json!(["liechtenstein"])
    );
}

#[tokio::test]
async fn zoom_differs_copies_nothing() {
    let (peer, _n) = home(
        regions(14, false, false, vec![region("liechtenstein", false)]),
        &[("liechtenstein", false)],
    )
    .await;
    let (m, d, dir) = local(regions(12, false, false, vec![region("monaco", false)])).await;
    let r = maps::sync(&peer, &m, &dir, 0).await.unwrap();
    assert!(r.regions_copied.is_empty());
    assert!(r.skipped.as_deref().unwrap().contains("zoom"), "{r:?}");
    assert!(d.lock().unwrap().adopted.is_empty());
    assert!(!dir.join("tiles").exists());
}

#[tokio::test]
async fn running_job_on_peer_copies_nothing() {
    let (peer, _n) = home(
        regions(14, false, true, vec![region("monaco", false)]),
        &[("monaco", false)],
    )
    .await;
    let (m, d, dir) = local(regions(14, false, false, vec![])).await;
    let r = maps::sync(&peer, &m, &dir, 0).await.unwrap();
    assert!(r.regions_copied.is_empty());
    assert!(r.skipped.as_deref().unwrap().contains("busy"), "{r:?}");
    assert!(d.lock().unwrap().adopted.is_empty());
}

#[tokio::test]
async fn routing_here_needs_road_data_from_peer() {
    let (peer, _n) = home(
        regions(14, false, false, vec![region("liechtenstein", false)]),
        &[("liechtenstein", false)],
    )
    .await;
    let (m, d, dir) = local(regions(14, true, false, vec![region("monaco", true)])).await;
    let r = maps::sync(&peer, &m, &dir, 0).await.unwrap();
    assert!(r.regions_copied.is_empty());
    assert_eq!(r.regions_without_road_data, ["liechtenstein"]);
    assert!(d.lock().unwrap().adopted.is_empty());
}

#[tokio::test]
async fn peer_maps_route_needs_signature() {
    let (_peer, n) = home(regions(14, false, false, vec![]), &[]).await;
    let r = reqwest::get(format!("{}/sync/maps/regions", n.base))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[test]
fn maps_kind_takes_tiles_and_road_data_only() {
    use rustmad_sync::manifest::valid_id;
    assert!(valid_id("maps", "tiles/monaco.pmtiles").is_some());
    assert!(valid_id("maps", "pbf/europe__monaco.osm.pbf").is_some());
    assert!(valid_id("maps", "catalog.json").is_some());
    assert!(valid_id("maps", "selection.json").is_none());
    assert!(valid_id("maps", "graph/roads.bin").is_none());
    assert!(valid_id("maps", "tiles/x/monaco.pmtiles").is_none());
    assert!(valid_id("maps", "pbf/monaco.osm.pbf.md5").is_none());
}

#[tokio::test]
async fn catalog_copied_when_missing_here_kept_when_present() {
    let (peer, n) = home(
        regions(14, false, false, vec![region("monaco", false)]),
        &[("monaco", false)],
    )
    .await;
    put(&n.dir.path().join("maps"), "catalog.json", "[\"peer\"]");
    let (m, _d, dir) = local(regions(14, false, false, vec![])).await;
    maps::sync(&peer, &m, &dir, 0).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("catalog.json")).unwrap(),
        "[\"peer\"]"
    );

    let (m2, _d2, dir2) = local(regions(14, false, false, vec![])).await;
    put(&dir2, "catalog.json", "[\"own\"]");
    maps::sync(&peer, &m2, &dir2, 0).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir2.join("catalog.json")).unwrap(),
        "[\"own\"]"
    );
}
