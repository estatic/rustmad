use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use md5::{Digest, Md5};
use rustmad_maps::pbf::download;
use std::sync::{Arc, Mutex};

struct Srv {
    body: Vec<u8>,
    md5: String,
    ranges: Mutex<Vec<String>>,
}

async fn file(State(s): State<Arc<Srv>>, h: HeaderMap) -> impl IntoResponse {
    if let Some(r) = h.get("range").and_then(|v| v.to_str().ok()) {
        s.ranges.lock().unwrap().push(r.to_string());
        let from: usize = r
            .trim_start_matches("bytes=")
            .trim_end_matches('-')
            .parse()
            .unwrap();
        return (StatusCode::PARTIAL_CONTENT, s.body[from..].to_vec()).into_response();
    }
    (StatusCode::OK, s.body.clone()).into_response()
}

async fn sum(State(s): State<Arc<Srv>>) -> String {
    format!("{}  x.osm.pbf\n", s.md5)
}

async fn serve(body: Vec<u8>, good_md5: bool) -> (String, Arc<Srv>) {
    let md5 = if good_md5 {
        Md5::digest(&body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    } else {
        "0".repeat(32)
    };
    let s = Arc::new(Srv {
        body,
        md5,
        ranges: Mutex::new(Vec::new()),
    });
    let app = axum::Router::new()
        .route("/x.osm.pbf", get(file))
        .route("/x.osm.pbf.md5", get(sum))
        .with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{a}/x.osm.pbf"), s)
}

fn body() -> Vec<u8> {
    (0..200_000u32).map(|i| (i % 251) as u8).collect()
}

#[tokio::test]
async fn pbf_resumes_with_range() {
    let (url, srv) = serve(body(), true).await;
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("x.osm.pbf");
    std::fs::write(d.path().join("x.osm.pbf.part"), &body()[..50_000]).unwrap();
    let last = Arc::new(Mutex::new((0u64, 0u64)));
    let l2 = last.clone();
    download(&reqwest::Client::new(), &url, &dest, &move |done, total| {
        *l2.lock().unwrap() = (done, total)
    })
    .await
    .unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body());
    assert_eq!(*srv.ranges.lock().unwrap(), ["bytes=50000-"]);
    assert_eq!(*last.lock().unwrap(), (200_000, 200_000));
    assert!(!d.path().join("x.osm.pbf.part").exists());
    // A second call with a good file is a no-op.
    download(&reqwest::Client::new(), &url, &dest, &|_, _| {})
        .await
        .unwrap();
    assert_eq!(srv.ranges.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn md5_mismatch_fails_and_removes() {
    let (url, _srv) = serve(body(), false).await;
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("x.osm.pbf");
    let e = download(&reqwest::Client::new(), &url, &dest, &|_, _| {})
        .await
        .unwrap_err();
    assert!(e.contains("md5"), "{e}");
    assert!(!dest.exists() && !d.path().join("x.osm.pbf.part").exists());
}
