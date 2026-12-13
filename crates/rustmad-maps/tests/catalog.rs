use rustmad_maps::catalog::{expand, parse_index, refresh, tree, Region};

const MINI: &[u8] = include_bytes!("fixtures/geofabrik-mini.json");

fn regions() -> Vec<Region> {
    parse_index(MINI).unwrap()
}

#[test]
fn drops_foreign_urls_and_missing_bbox() {
    let ids: Vec<String> = regions().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, ["europe", "liechtenstein", "monaco"]);
}

#[test]
fn bbox_from_geometry() {
    let r = regions();
    let li = r.iter().find(|r| r.id == "liechtenstein").unwrap();
    assert_eq!(li.bbox, [9.4711, 47.0477, 9.6362, 47.2713]);
    let mc = r.iter().find(|r| r.id == "monaco").unwrap();
    assert_eq!(mc.bbox, [7.4086, 43.4838, 7.5957, 43.7529]);
}

#[test]
fn tree_nests_children() {
    let t = tree(&regions());
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].id, "europe");
    let kids: Vec<&str> = t[0].children.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(kids, ["liechtenstein", "monaco"]);
}

#[test]
fn expand_parent_to_leaves() {
    let r = regions();
    assert_eq!(expand(&r, &["europe".into()]), ["liechtenstein", "monaco"]);
    assert_eq!(
        expand(&r, &["monaco".into(), "europe".into(), "monaco".into()]),
        ["liechtenstein", "monaco"]
    );
    assert!(expand(&r, &["atlantis".into()]).is_empty());
}

#[tokio::test]
async fn refresh_keeps_old_on_bad_download() {
    let app = axum::Router::new().route("/index.json", axum::routing::get(|| async { "not json" }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("catalog.json"), MINI).unwrap();
    let p = dir.path().join("maps.toml");
    std::fs::write(
        &p,
        format!(
            "token = \"{}\"\ndir = \"{}\"\ncatalog_url = \"http://{addr}/index.json\"\n",
            "t".repeat(32),
            dir.path().display()
        ),
    )
    .unwrap();
    let cfg = rustmad_maps::config::Config::load(&p).unwrap();
    assert!(refresh(&cfg).await.is_err());
    assert_eq!(
        std::fs::read(dir.path().join("catalog.json")).unwrap(),
        MINI
    );
    assert!(!dir.path().join("catalog.json.tmp").exists());
}

#[test]
fn names_without_html() {
    let raw = r#"{"features":[{"properties":{"id":"swietokrzyskie","name":"Województwo świętokrzyskie<br />(Świętokrzyskie Voivodeship)","urls":{"pbf":"https://download.geofabrik.de/europe/poland/swietokrzyskie-latest.osm.pbf"}},
      "geometry":{"type":"Polygon","coordinates":[[[20,50],[21,50],[21,51],[20,50]]]}}]}"#;
    let r = parse_index(raw.as_bytes()).unwrap();
    assert_eq!(
        r[0].name,
        "Województwo świętokrzyskie (Świętokrzyskie Voivodeship)"
    );
}

/// A stored catalog may come from another node (node sync): every region is checked again.
#[test]
fn load_drops_bad_regions_of_a_stored_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("maps.toml");
    std::fs::write(
        &p,
        format!(
            "token = \"{}\"\ndir = \"{}\"\n",
            "t".repeat(32),
            dir.path().display()
        ),
    )
    .unwrap();
    let cfg = rustmad_maps::config::Config::load(&p).unwrap();
    let good = "https://download.geofabrik.de/europe/monaco-latest.osm.pbf";
    let stored = serde_json::json!([
        {"id": "monaco", "parent": null, "name": "Monaco", "pbf_url": good, "bbox": [7.4, 43.7, 7.5, 43.8]},
        {"id": "evil", "parent": null, "name": "Evil", "pbf_url": "http://10.0.0.1/x.pbf", "bbox": [0.0, 0.0, 1.0, 1.0]},
        {"id": "../up", "parent": null, "name": "Up", "pbf_url": good, "bbox": [0.0, 0.0, 1.0, 1.0]},
        {"id": "dots", "parent": null, "name": "Dots", "pbf_url": "https://download.geofabrik.de/../x.pbf", "bbox": [0.0, 0.0, 1.0, 1.0]},
        {"id": "far", "parent": null, "name": "Far", "pbf_url": good, "bbox": [0.0, 0.0, 1.0, 500.0]},
        {"id": "html", "parent": null, "name": "<img src=x onerror=alert(1)>Mon", "pbf_url": good, "bbox": [0.0, 0.0, 1.0, 1.0]},
        {"id": "kid", "parent": "../x", "name": "Kid", "pbf_url": good, "bbox": [0.0, 0.0, 1.0, 1.0]}
    ]);
    std::fs::write(dir.path().join("catalog.json"), stored.to_string()).unwrap();
    let got = rustmad_maps::catalog::load(&cfg).unwrap();
    let ids: Vec<&str> = got.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["monaco", "html"]);
    assert!(!got[1].name.contains('<'), "{}", got[1].name);
}
