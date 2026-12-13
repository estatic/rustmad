mod common;
use common::fake_core::{self, point, CORE_TOKEN};
use common::{pair_fixed, serve_with, KEY};
use rustmad_sync::index::{self, Core};
use rustmad_sync::peer::Role;
use rustmad_sync::sign::Conn;

/// The home node: a sync service in front of its core. Returns (conn to it, its core data).
async fn home(points: Vec<serde_json::Value>) -> (Conn, fake_core::Shared, common::Node) {
    let (core_url, data) = fake_core::start("e", points).await;
    let n = serve_with(
        "home",
        &format!("core_url = \"{core_url}\"\ncore_token = \"{CORE_TOKEN}\"\n"),
    )
    .await;
    pair_fixed(&n);
    let conn = Conn {
        client: reqwest::Client::new(),
        base: n.base.clone(),
        key: KEY,
        from: Role::Joiner,
        offset: 0,
    };
    (conn, data, n)
}

async fn local(model: &str, points: Vec<serde_json::Value>) -> (Core, fake_core::Shared) {
    let (url, data) = fake_core::start(model, points).await;
    (Core::new(reqwest::Client::new(), &url, CORE_TOKEN), data)
}

#[tokio::test]
async fn first_sync_copies_every_series() {
    let (peer, _pd, _n) = home(vec![
        point(1, &["a"]),
        point(2, &["b"]),
        point(3, &["a", "b"]),
    ])
    .await;
    let (core, ld) = local("e", vec![]).await;
    let r = index::sync(&peer, &core, &[]).await.unwrap();
    assert_eq!(r.series_copied, 2);
    assert_eq!(r.skipped, None);
    let d = ld.lock().unwrap();
    let mut ids: Vec<u64> = d.points["library"]
        .iter()
        .map(|p| p["id"].as_u64().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, [1, 2, 3]);
}

#[tokio::test]
async fn incremental_copies_points_of_missing_series_only() {
    let (peer, _pd, _n) = home(vec![point(1, &["a"]), point(2, &["b"]), point(3, &["b"])]).await;
    let (core, ld) = local("e", vec![point(1, &["a"])]).await;
    let r = index::sync(&peer, &core, &[]).await.unwrap();
    assert_eq!(r.series_copied, 1);
    let d = ld.lock().unwrap();
    assert_eq!(d.posted, 2, "only the points of series b travel");
    assert_eq!(d.points["library"].len(), 3);
}

#[tokio::test]
async fn points_skipped_when_embed_model_differs() {
    let (peer, _pd, _n) = home(vec![point(1, &["file:x.pdf"])]).await;
    let (core, ld) = local("other-model", vec![]).await;
    let r = index::sync(&peer, &core, &["x.pdf".to_string()])
        .await
        .unwrap();
    assert!(r.skipped.as_deref().unwrap().contains("model"), "{r:?}");
    let d = ld.lock().unwrap();
    assert_eq!(d.posted, 0);
    // The upload is still adopted, to be indexed here.
    assert_eq!(d.adopted, [("x.pdf".to_string(), false)]);
}

#[tokio::test]
async fn uploads_adopted_indexed_when_their_points_came() {
    let (peer, _pd, _n) = home(vec![point(1, &["file:x.pdf"])]).await;
    let (core, ld) = local("e", vec![]).await;
    let r = index::sync(&peer, &core, &["x.pdf".to_string(), "y.pdf".to_string()])
        .await
        .unwrap();
    assert_eq!(r.adopted_indexed, 1);
    assert_eq!(r.adopted_new, 1);
    let d = ld.lock().unwrap();
    assert_eq!(
        d.adopted,
        [("x.pdf".to_string(), true), ("y.pdf".to_string(), false)]
    );
}

#[tokio::test]
async fn many_points_go_in_batches() {
    let pts: Vec<_> = (0..600).map(|i| point(i, &["big"])).collect();
    let (peer, _pd, _n) = home(pts).await;
    let (core, ld) = local("e", vec![]).await;
    let r = index::sync(&peer, &core, &[]).await.unwrap();
    assert_eq!(r.points_inserted, 600);
    assert_eq!(ld.lock().unwrap().points["library"].len(), 600);
}

#[tokio::test]
async fn peer_index_routes_need_signature() {
    let (_peer, _pd, n) = home(vec![]).await;
    let r = reqwest::get(format!("{}/sync/index/info", n.base))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

/// A peer that lists one series and then streams one endless line for it.
async fn endless_peer() -> Conn {
    use axum::routing::get;
    let app = axum::Router::new()
        .route(
            "/sync/index/info",
            get(|| async { axum::Json(serde_json::json!({"embed_model": "e", "embed_dim": 4, "collections": ["library"]})) }),
        )
        .route(
            "/sync/index/series",
            get(|| async { axum::Json(serde_json::json!({"series": ["big"]})) }),
        )
        .route(
            "/sync/index/points",
            get(|| async {
                axum::body::Body::from_stream(futures_util::stream::repeat_with(|| {
                    Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![b'x'; 256 * 1024]))
                }))
            }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Conn {
        client: reqwest::Client::new(),
        base: format!("http://{a}"),
        key: KEY,
        from: Role::Joiner,
        offset: 0,
    }
}

#[tokio::test]
async fn an_endless_line_stops_the_series() {
    let peer = endless_peer().await;
    let (core, ld) = local("e", vec![]).await;
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        index::sync(&peer, &core, &[]),
    )
    .await
    .expect("must stop at the line limit");
    let e = r.unwrap_err();
    assert!(e.contains("too long"), "{e}");
    assert_eq!(ld.lock().unwrap().posted, 0);
}
