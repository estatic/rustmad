//! Geo index through the core: CLI, library build, public reads, MCP, operations.

use rustmad_core::config::ProviderCfg;
use rustmad_core::embed::Embedder;
use rustmad_core::geoindex::{build_library, SharedGeo};
use rustmad_core::http::{router, AppState};
use rustmad_core::qdrant::QdrantClient;
use rustmad_core::search::SearchService;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

const API: &str = "api-secret";
const OPS: &str = "ops-secret";

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustmad-geoapi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("geo")).unwrap();
    d
}

async fn serve(name: &str) -> String {
    let d = dir(name);
    std::fs::write(
        d.join("geo/wiki_hr.jsonl"),
        [
            r#"{"lat":45.8131,"lon":15.9775,"path":"A/Zagreb","title":"Zagreb"}"#,
            r#"{"lat":45.4929,"lon":15.5553,"path":"A/Karlovac","title":"Karlovac"}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let cfg = ProviderCfg {
        base_url: "http://127.0.0.1:1".into(),
        model: "m".into(),
        api_key: None,
        ..Default::default()
    };
    let search = SearchService::new(
        QdrantClient::new("http://127.0.0.1:1"),
        Embedder::new(&cfg, "e"),
    );
    let state = AppState::new(Arc::new(search))
        .with_api_token(Some(API.into()))
        .with_ops_token(Some(OPS.into()))
        .with_geo(Arc::new(SharedGeo::new(d)));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router(state)).await.unwrap() });
    format!("http://{a}")
}

#[test]
fn cli_geo_index() {
    let c = rustmad_core::cli::parse(&["geo-index".into(), "/etc/r.toml".into()]).unwrap();
    assert_eq!(
        c,
        rustmad_core::cli::Command::GeoIndex {
            config: "/etc/r.toml".into()
        }
    );
}

#[test]
fn library_build_writes_one_file_per_book() {
    let d = dir("lib");
    let lib = d.join("library");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/wikibooks_be_all_nopic_2017-02.zim"),
        lib.join("wb.zim"),
    )
    .unwrap();
    let n = build_library(&lib, &d, &|_, _| {}).unwrap();
    assert!(d.join("geo/wb.jsonl").exists());
    assert_eq!(n, rustmad_core::geoindex::GeoIndex::load(&d).len());
}

#[tokio::test]
async fn near_is_public_with_reader_links() {
    let u = serve("near").await;
    let v: Value = reqwest::get(format!(
        "{u}/geo/near?lat=45.80&lon=15.97&radius_km=60&limit=5"
    ))
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(v[0]["title"], "Zagreb", "{v}");
    assert_eq!(v[0]["reader"], "/reader?book=wiki_hr&path=A%2FZagreb");
    let bad = reqwest::get(format!("{u}/geo/near?lat=x&lon=15"))
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
}

#[tokio::test]
async fn along_is_public_but_checks_origin() {
    let u = serve("along").await;
    let body = json!({"line": [[15.98, 45.81], [15.55, 45.49]], "radius_m": 5000});
    let c = reqwest::Client::new();
    let ok = c
        .post(format!("{u}/geo/along"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    let v: Value = ok.json().await.unwrap();
    assert_eq!(v.as_array().unwrap().len(), 2);
    let foreign = c
        .post(format!("{u}/geo/along"))
        .header("Origin", "https://evil.example")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), 403);
    let too_wide = c
        .post(format!("{u}/geo/along"))
        .json(&json!({"line": [[15.0, 45.0], [15.1, 45.0]], "radius_m": 100000}))
        .send()
        .await
        .unwrap();
    assert_eq!(too_wide.status(), 400);
}

#[tokio::test]
async fn mcp_library_near() {
    let u = serve("mcp").await;
    let call = |method: &str, params: Value| {
        let u = u.clone();
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        async move {
            reqwest::Client::new()
                .post(format!("{u}/mcp"))
                .bearer_auth(API)
                .json(&body)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    assert!(call("tools/list", json!({}))
        .await
        .to_string()
        .contains("\"library_near\""));
    let r = call(
        "tools/call",
        json!({"name": "library_near", "arguments": {"lat": 45.8, "lon": 15.97, "radius_km": 60}}),
    )
    .await;
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("Zagreb") && text.contains("Karlovac"),
        "{text}"
    );
}

#[tokio::test]
async fn geo_job_needs_ops_and_a_library() {
    let u = serve("job").await;
    let c = reqwest::Client::new();
    assert_eq!(
        c.post(format!("{u}/ops/geo/index"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let r = c
        .post(format!("{u}/ops/geo/index"))
        .bearer_auth(OPS)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 503, "no ingest service configured");
}
