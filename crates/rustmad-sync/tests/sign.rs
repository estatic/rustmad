mod common;
use common::serve;
use rustmad_sync::peer::{self, Peer};
use rustmad_sync::sign;

const KEY: [u8; 32] = [9u8; 32];

fn pair(n: &common::Node) -> Peer {
    let p = Peer {
        name: "laptop".into(),
        url: "https://10.0.0.7".into(),
        key: KEY,
        cert_sha256: None,
        paired_at: 1,
    };
    peer::save(&n.state.cfg.peer_file, &p).unwrap();
    p
}

#[tokio::test]
async fn unsigned_request_rejected() {
    let n = serve("home").await;
    pair(&n);
    let r = reqwest::get(format!("{}/sync/ping", n.base)).await.unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn signed_request_accepted() {
    let n = serve("home").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        0,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["name"], "home");
}

#[tokio::test]
async fn signed_post_with_body_accepted_and_tampered_body_rejected() {
    let n = serve("home").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        0,
        reqwest::Method::POST,
        "/sync/ping",
        b"{\"a\":1}",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 200);
    // The same header with another body.
    let ts = sign::now();
    let mac = sign::mac(
        &p.key,
        "POST",
        "/sync/ping",
        ts,
        &sign::body_hash(b"{\"a\":1}"),
    );
    let r = c
        .post(format!("{}/sync/ping", n.base))
        .header(sign::HEADER, format!("{ts}:{}", rustmad_sync::hex(&mac)))
        .body("{\"a\":2}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn stale_signature_rejected() {
    let n = serve("home").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        -301,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 401);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "clock");
    let their = v["now"].as_i64().unwrap();
    assert!((their - sign::now()).abs() <= 2);
    // A clock too far ahead is refused too.
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        1000,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn wrong_key_rejected() {
    let n = serve("home").await;
    pair(&n);
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &[1u8; 32],
        0,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 401);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "signature");
}

#[tokio::test]
async fn query_is_signed() {
    let n = serve("home").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    let ts = sign::now();
    let mac = sign::mac(&p.key, "GET", "/sync/ping?a=1", ts, &sign::body_hash(b""));
    let r = c
        .get(format!("{}/sync/ping?a=2", n.base))
        .header(sign::HEADER, format!("{ts}:{}", rustmad_sync::hex(&mac)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn no_peer_means_401_everywhere() {
    let n = serve("home").await;
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &KEY,
        0,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 401);
    // Pairing stays open (it has its own code check).
    let r = c
        .post(format!("{}/sync/pair", n.base))
        .json(&serde_json::json!({"code": "AAAAAAAA", "name": "x", "url": "https://h"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "none");
}

#[test]
fn mac_covers_every_part() {
    let b = sign::body_hash(b"x");
    let m = sign::mac(&KEY, "GET", "/p", 10, &b);
    assert_ne!(m, sign::mac(&KEY, "POST", "/p", 10, &b));
    assert_ne!(m, sign::mac(&KEY, "GET", "/q", 10, &b));
    assert_ne!(m, sign::mac(&KEY, "GET", "/p", 11, &b));
    assert_ne!(m, sign::mac(&KEY, "GET", "/p", 10, &sign::body_hash(b"y")));
    assert!(sign::verify(&KEY, "GET", "/p", 10, &b, &m, 10).is_ok());
}
