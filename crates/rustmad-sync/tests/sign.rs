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
        role: rustmad_sync::peer::Role::Issuer,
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
        rustmad_sync::peer::Role::Joiner,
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
        rustmad_sync::peer::Role::Joiner,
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
    let nonce = "00112233445566778899aabbccddeeff";
    let mac = sign::mac(
        &p.key,
        "joiner->issuer",
        "POST",
        "/sync/ping",
        ts,
        nonce,
        &sign::body_hash(b"{\"a\":1}"),
    );
    let r = c
        .post(format!("{}/sync/ping", n.base))
        .header(
            sign::HEADER,
            format!("{ts}:{nonce}:{}", rustmad_sync::hex(&mac)),
        )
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
        rustmad_sync::peer::Role::Joiner,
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
        rustmad_sync::peer::Role::Joiner,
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
        rustmad_sync::peer::Role::Joiner,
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
    let nonce = "00112233445566778899aabbccddeeff";
    let mac = sign::mac(
        &p.key,
        "joiner->issuer",
        "GET",
        "/sync/ping?a=1",
        ts,
        nonce,
        &sign::body_hash(b""),
    );
    let r = c
        .get(format!("{}/sync/ping?a=2", n.base))
        .header(
            sign::HEADER,
            format!("{ts}:{nonce}:{}", rustmad_sync::hex(&mac)),
        )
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
        rustmad_sync::peer::Role::Joiner,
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
    let n = "aa";
    let m = sign::mac(&KEY, "home", "GET", "/p", 10, n, &b);
    assert_ne!(m, sign::mac(&KEY, "laptop", "GET", "/p", 10, n, &b));
    assert_ne!(m, sign::mac(&KEY, "home", "POST", "/p", 10, n, &b));
    assert_ne!(m, sign::mac(&KEY, "home", "GET", "/q", 10, n, &b));
    assert_ne!(m, sign::mac(&KEY, "home", "GET", "/p", 11, n, &b));
    assert_ne!(m, sign::mac(&KEY, "home", "GET", "/p", 10, "ab", &b));
    assert_ne!(
        m,
        sign::mac(&KEY, "home", "GET", "/p", 10, n, &sign::body_hash(b"y"))
    );
}

#[tokio::test]
async fn replayed_request_rejected() {
    let n = serve("home").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    let req = sign::signed(
        &c,
        &n.base,
        &p.key,
        0,
        rustmad_sync::peer::Role::Joiner,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .build()
    .unwrap();
    let again = req.try_clone().unwrap();
    assert_eq!(c.execute(req).await.unwrap().status(), 200);
    let r = c.execute(again).await.unwrap();
    assert_eq!(r.status(), 401);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "replay");
}

#[tokio::test]
async fn request_signed_for_another_node_rejected() {
    let n = serve("home").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    // Signed as the home side (a request home sent to the laptop), reflected back to home.
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        0,
        rustmad_sync::peer::Role::Issuer,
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
async fn same_names_cannot_reflect() {
    // Both nodes named alike: the direction in the mac still differs.
    let n = serve("rustmad").await;
    let p = pair(&n);
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        0,
        rustmad_sync::peer::Role::Issuer,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 401);
    let r = sign::signed(
        &c,
        &n.base,
        &p.key,
        0,
        rustmad_sync::peer::Role::Joiner,
        reqwest::Method::GET,
        "/sync/ping",
        b"",
    )
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 200);
}
