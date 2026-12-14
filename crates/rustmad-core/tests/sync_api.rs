//! `/ops/sync/*`: what the sync component reads and writes in the index. Its own token.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::http::{router, AppState};
use rustmad_core::index::DiskIndex;
use rustmad_core::qdrant::{Point, PointId};
use rustmad_core::search::SearchService;
use rustmad_core::store::Store;
use serde_json::{json, Value};
use std::sync::Arc;

const OPS: &str = "ops-secret";
const SYNC: &str = "sync-secret";

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-syncapi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn pt(id: u64, v: [f32; 4], series: &[&str]) -> Point {
    let sources: Vec<Value> = series
        .iter()
        .map(|s| json!({"series": s, "url": format!("u/{s}"), "title": "t"}))
        .collect();
    Point {
        id: PointId::Num(id),
        vector: v.to_vec(),
        payload: json!({"type": "chunk", "text": format!("text {id}"), "sources": sources}),
        sparse: None,
    }
}

struct Node {
    url: String,
    idx: DiskIndex,
    lib: std::path::PathBuf,
}

async fn node(name: &str, model: &str, points: Vec<Point>) -> Node {
    let d = tmp(name);
    let idx = DiskIndex::open(d.clone(), Some(16)).unwrap();
    idx.ensure_collection("library", 4).await.unwrap();
    if !points.is_empty() {
        idx.upsert("library", points).await.unwrap();
    }
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(Store::Disk(idx.clone()), Embedder::new(&cfg, model));
    let lib = d.join("library");
    std::fs::create_dir_all(&lib).unwrap();
    let files = rustmad_core::files::FileStore::new(lib.clone(), d.join("files.json"));
    let state = AppState::new(Arc::new(search))
        .with_files(Arc::new(files))
        .with_ops_token(Some(OPS.into()))
        .with_sync_ops_token(Some(SYNC.into()))
        .with_embed_dim(4);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    Node {
        url: format!("http://{a}"),
        idx,
        lib,
    }
}

fn c() -> reqwest::Client {
    reqwest::Client::new()
}

#[tokio::test]
async fn sync_token_only_opens_ops_sync() {
    let n = node("token", "e", vec![]).await;
    let r = c()
        .get(format!("{}/ops/settings", n.url))
        .bearer_auth(SYNC)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = c()
        .get(format!("{}/ops/sync/info", n.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = c()
        .get(format!("{}/ops/sync/info", n.url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = c()
        .get(format!("{}/ops/sync/info", n.url))
        .bearer_auth(SYNC)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["embed_model"], "e");
    assert_eq!(v["embed_dim"], 4);
    assert_eq!(v["collections"], json!(["library"]));
}

#[tokio::test]
async fn series_lists_each_series_once() {
    let n = node(
        "series",
        "e",
        vec![
            pt(1, [1., 0., 0., 0.], &["file:a.pdf"]),
            pt(2, [0., 1., 0., 0.], &["file:a.pdf", "wiki"]),
            pt(3, [0., 0., 1., 0.], &["Wikipedia_ru"]),
        ],
    )
    .await;
    let v: Value = c()
        .get(format!("{}/ops/sync/series?collection=library", n.url))
        .bearer_auth(SYNC)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["series"], json!(["Wikipedia_ru", "file:a.pdf", "wiki"]));
}

async fn export(n: &Node, series: &str) -> String {
    let r = c()
        .get(format!(
            "{}/ops/sync/points?collection=library&series={series}",
            n.url
        ))
        .bearer_auth(SYNC)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    r.text().await.unwrap()
}

async fn import(n: &Node, model: &str, dim: u64, body: String) -> reqwest::Response {
    c().post(format!("{}/ops/sync/points?collection=library", n.url))
        .bearer_auth(SYNC)
        .header("x-embed-model", model)
        .header("x-embed-dim", dim.to_string())
        .body(body)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn points_roundtrip_ndjson() {
    let a = node(
        "rt-a",
        "e",
        vec![
            pt(1, [1., 0., 0., 0.], &["file:a.pdf"]),
            pt(2, [0., 1., 0., 0.], &["wiki"]),
        ],
    )
    .await;
    let b = node("rt-b", "e", vec![]).await;
    let lines = export(&a, "file%3Aa.pdf").await;
    assert_eq!(lines.lines().count(), 1, "{lines}");
    let r = import(&b, "e", 4, lines).await;
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["inserted"], 1);
    let got = b
        .idx
        .get_points("library", &[PointId::Num(1)])
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].payload["sources"][0]["series"], "file:a.pdf");
    let hits = b
        .idx
        .search_dense("library", vec![1., 0., 0., 0.], 1)
        .await
        .unwrap();
    assert_eq!(hits[0].id, PointId::Num(1));
}

#[tokio::test]
async fn import_merges_sources_of_an_existing_point() {
    let a = node(
        "merge-a",
        "e",
        vec![pt(1, [1., 0., 0., 0.], &["file:a.pdf"])],
    )
    .await;
    let b = node("merge-b", "e", vec![pt(1, [1., 0., 0., 0.], &["wiki"])]).await;
    let r = import(&b, "e", 4, export(&a, "file%3Aa.pdf").await).await;
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["inserted"], 0);
    assert_eq!(v["merged"], 1);
    let got = b
        .idx
        .get_points("library", &[PointId::Num(1)])
        .await
        .unwrap();
    let series: Vec<&str> = got[0].payload["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["series"].as_str().unwrap())
        .collect();
    assert_eq!(series, ["wiki", "file:a.pdf"]);
    // Importing again changes nothing.
    let r = import(&b, "e", 4, export(&a, "file%3Aa.pdf").await).await;
    let v: Value = r.json().await.unwrap();
    assert_eq!(
        (v["inserted"].as_u64(), v["merged"].as_u64()),
        (Some(0), Some(0))
    );
}

#[tokio::test]
async fn points_refused_on_embed_mismatch() {
    let a = node("mm-a", "e", vec![pt(1, [1., 0., 0., 0.], &["wiki"])]).await;
    let b = node("mm-b", "other-model", vec![]).await;
    let r = import(&b, "e", 4, export(&a, "wiki").await).await;
    assert_eq!(r.status(), 409);
    let b2 = node("mm-b2", "e", vec![]).await;
    let r = import(&b2, "e", 8, export(&a, "wiki").await).await;
    assert_eq!(r.status(), 409);
    assert!(b2
        .idx
        .get_points("library", &[PointId::Num(1)])
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn bad_lines_are_refused_whole() {
    let b = node("bad", "e", vec![]).await;
    let body = format!(
        "{}\n{{\"id\": 2, \"vector\": [1,2], \"payload\": {{}}}}\n",
        json!({"id": 1, "vector": [1.0, 0.0, 0.0, 0.0], "payload": {"sources": []}})
    );
    let r = import(&b, "e", 4, body).await;
    assert_eq!(r.status(), 400);
    assert!(b
        .idx
        .get_points("library", &[PointId::Num(1)])
        .await
        .unwrap()
        .is_empty());
}

async fn adopt(n: &Node, name: &str, indexed: bool) -> reqwest::Response {
    c().post(format!("{}/ops/sync/adopt", n.url))
        .bearer_auth(SYNC)
        .json(&json!({"name": name, "indexed": indexed}))
        .send()
        .await
        .unwrap()
}

async fn files(n: &Node) -> Value {
    c().get(format!("{}/ops/files", n.url))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn adopt_adds_manifest_entry_without_indexing() {
    let n = node("adopt", "e", vec![]).await;
    std::fs::write(n.lib.join("notes.pdf"), b"%PDF").unwrap();
    std::fs::write(n.lib.join("talk.mp3"), b"ID3").unwrap();
    assert_eq!(adopt(&n, "notes.pdf", true).await.status(), 200);
    assert_eq!(adopt(&n, "talk.mp3", false).await.status(), 200);
    let v = files(&n).await;
    let f = |name: &str| {
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .cloned()
            .unwrap()
    };
    assert_eq!(f("notes.pdf")["state"], "indexed");
    assert_eq!(f("notes.pdf")["size"], 4);
    assert_eq!(f("talk.mp3")["state"], "new");
    // Adopting again keeps the entry as it is.
    assert_eq!(adopt(&n, "talk.mp3", true).await.status(), 200);
    assert_eq!(f_state(&files(&n).await, "talk.mp3"), "new");
}

fn f_state(v: &Value, name: &str) -> String {
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .unwrap()["state"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn adopt_refuses_missing_and_bad_names() {
    let n = node("adopt-bad", "e", vec![]).await;
    assert_eq!(adopt(&n, "absent.pdf", true).await.status(), 404);
    assert_eq!(adopt(&n, "../x.pdf", true).await.status(), 400);
    std::fs::create_dir_all(n.lib.join("sub")).unwrap();
    assert_eq!(adopt(&n, "sub", true).await.status(), 400);
    std::os::unix::fs::symlink("/etc/hostname", n.lib.join("l.pdf")).unwrap();
    assert_eq!(adopt(&n, "l.pdf", true).await.status(), 400);
}
