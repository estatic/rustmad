mod common;
use common::{pair_fixed, serve_with, KEY};
use rustmad_sync::manifest::{self, Item};
use rustmad_sync::receive::{self, ReceiveError};
use rustmad_sync::sign;
use std::path::Path;

const KINDS: &str = r#"
[[kinds]]
kind = "books"
dir = "{dir}/library"
[[kinds]]
kind = "uploads"
dir = "{dir}/library"
[[kinds]]
kind = "models"
dir = "{dir}/models"
"#;

fn put(p: &Path, body: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn sha(b: &[u8]) -> String {
    rustmad_sync::hex(&sign::body_hash(b))
}

#[test]
fn scan_lists_relative_paths_and_skips_part_files() {
    let d = tempfile::tempdir().unwrap();
    let lib = d.path().join("library");
    put(&lib.join("a.zim"), b"zim-a");
    put(&lib.join("B.ZIM"), b"zim-b");
    put(&lib.join("notes.pdf"), b"pdf");
    put(&lib.join("x.zim.part"), b"half");
    put(&lib.join(".hidden"), b"h");
    let models = d.path().join("models");
    put(&models.join("chat/q.gguf"), b"chat");
    put(&models.join("embed/e.gguf"), b"embed");
    put(&models.join("chat/readme.txt"), b"no");
    let cache = d.path().join("cache.json");
    let books = manifest::scan("books", &lib, &cache).unwrap();
    let ids: Vec<_> = books.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["B.ZIM", "a.zim"]);
    assert_eq!(books[1].sha256, sha(b"zim-a"));
    assert_eq!(books[1].size, 5);
    let ups = manifest::scan("uploads", &lib, &cache).unwrap();
    assert_eq!(
        ups.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["notes.pdf"]
    );
    let m = manifest::scan("models", &models, &cache).unwrap();
    assert_eq!(
        m.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["chat/q.gguf", "embed/e.gguf"]
    );
    let extra = manifest::scan("lora-news", &models, &cache).unwrap();
    assert_eq!(extra.len(), 3);
}

#[test]
fn scan_refuses_symlink_escape() {
    let d = tempfile::tempdir().unwrap();
    let lib = d.path().join("library");
    put(&lib.join("a.zim"), b"a");
    put(&d.path().join("secret.zim"), b"s");
    std::os::unix::fs::symlink(d.path().join("secret.zim"), lib.join("s.zim")).unwrap();
    std::os::unix::fs::symlink(d.path(), lib.join("up")).unwrap();
    let items = manifest::scan("books", &lib, &d.path().join("c.json")).unwrap();
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["a.zim"]
    );
    let items = manifest::scan("misc", &lib, &d.path().join("c.json")).unwrap();
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["a.zim"]
    );
}

#[test]
fn hash_cache_is_reused_and_invalidated_on_change() {
    let d = tempfile::tempdir().unwrap();
    let lib = d.path().join("library");
    put(&lib.join("a.zim"), b"one");
    let cache = d.path().join("cache.json");
    let first = manifest::scan("books", &lib, &cache).unwrap();
    assert!(cache.exists());
    put(&lib.join("a.zim"), b"two!");
    let second = manifest::scan("books", &lib, &cache).unwrap();
    assert_ne!(first[0].sha256, second[0].sha256);
    assert_eq!(second[0].sha256, sha(b"two!"));
}

async fn get_signed(base: &str, path: &str) -> reqwest::Response {
    let c = reqwest::Client::new();
    sign::signed(
        &c,
        base,
        &KEY,
        0,
        rustmad_sync::peer::Role::Joiner,
        reqwest::Method::GET,
        path,
        b"",
    )
    .send()
    .await
    .unwrap()
}

#[tokio::test]
async fn manifest_pages_by_id() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    let lib = n.dir.path().join("library");
    for i in 0..5 {
        put(&lib.join(format!("b{i}.zim")), format!("z{i}").as_bytes());
    }
    let r = get_signed(&n.base, "/sync/manifest?kind=books&limit=2").await;
    assert_eq!(r.status(), 200);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert_eq!(v["next"], "b1.zim");
    let r = get_signed(&n.base, "/sync/manifest?kind=books&limit=2&after=b3.zim").await;
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["items"][0]["id"], "b4.zim");
    assert_eq!(v["next"], serde_json::Value::Null);
    let r = get_signed(&n.base, "/sync/manifest?kind=nope").await;
    assert_eq!(r.status(), 404);
    // Unsigned: nothing listed.
    let r = reqwest::get(format!("{}/sync/manifest?kind=books", n.base))
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn item_path_traversal_rejected() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    put(&n.dir.path().join("secret.zim"), b"s");
    put(&n.dir.path().join("library/a.zim"), b"a");
    for id in [
        "..%2Fsecret.zim",
        "%2Fetc%2Fpasswd",
        "",
        "x%2F..%2F..%2Fsecret.zim",
        ".hidden",
    ] {
        let r = get_signed(&n.base, &format!("/sync/item/books?id={id}")).await;
        assert_eq!(r.status(), 400, "{id}");
    }
    // A file that is not of this kind.
    put(&n.dir.path().join("library/n.pdf"), b"p");
    let r = get_signed(&n.base, "/sync/item/books?id=n.pdf").await;
    assert_eq!(r.status(), 400);
    let r = get_signed(&n.base, "/sync/item/books?id=a.zim").await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"a");
}

#[tokio::test]
async fn item_range_gives_the_rest() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    put(&n.dir.path().join("library/a.zim"), b"0123456789");
    let c = reqwest::Client::new();
    let r = sign::signed(
        &c,
        &n.base,
        &KEY,
        0,
        rustmad_sync::peer::Role::Joiner,
        reqwest::Method::GET,
        "/sync/item/books?id=a.zim",
        b"",
    )
    .header("range", "bytes=4-")
    .send()
    .await
    .unwrap();
    assert_eq!(r.status(), 206);
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"456789");
}

fn conn(n: &common::Node) -> sign::Conn {
    sign::Conn {
        client: reqwest::Client::new(),
        base: n.base.clone(),
        key: KEY,
        from: rustmad_sync::peer::Role::Joiner,
        offset: 0,
    }
}

fn item(id: &str, body: &[u8]) -> Item {
    Item {
        kind: "books".into(),
        id: id.into(),
        size: body.len() as u64,
        sha256: sha(body),
    }
}

#[tokio::test]
async fn receive_partial_then_resume() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    let body: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    put(&n.dir.path().join("library/big.zim"), &body);
    let dest = tempfile::tempdir().unwrap();
    // A cut transfer left the first half.
    put(&dest.path().join("big.zim.part"), &body[..50_000]);
    let got = receive::fetch_item(&conn(&n), &item("big.zim", &body), dest.path(), 0)
        .await
        .unwrap();
    assert_eq!(got, dest.path().join("big.zim"));
    assert_eq!(std::fs::read(&got).unwrap(), body);
    assert!(!dest.path().join("big.zim.part").exists());
}

#[tokio::test]
async fn receive_bad_hash_keeps_no_file() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    put(&n.dir.path().join("library/a.zim"), b"real");
    let dest = tempfile::tempdir().unwrap();
    let mut it = item("a.zim", b"real");
    it.sha256 = sha(b"fake");
    let e = receive::fetch_item(&conn(&n), &it, dest.path(), 0)
        .await
        .unwrap_err();
    assert!(matches!(e, ReceiveError::Hash), "{e:?}");
    assert!(!dest.path().join("a.zim").exists());
    assert!(!dest.path().join("a.zim.part").exists());
}

#[tokio::test]
async fn receive_never_overwrites() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    put(&n.dir.path().join("library/a.zim"), b"theirs");
    let dest = tempfile::tempdir().unwrap();
    put(&dest.path().join("a.zim"), b"mine");
    let e = receive::fetch_item(&conn(&n), &item("a.zim", b"theirs"), dest.path(), 0)
        .await
        .unwrap_err();
    assert!(matches!(e, ReceiveError::Exists), "{e:?}");
    assert_eq!(std::fs::read(dest.path().join("a.zim")).unwrap(), b"mine");
    // The same file already here: nothing to do.
    let dest2 = tempfile::tempdir().unwrap();
    put(&dest2.path().join("a.zim"), b"theirs");
    let got = receive::fetch_item(&conn(&n), &item("a.zim", b"theirs"), dest2.path(), 0)
        .await
        .unwrap();
    assert_eq!(got, dest2.path().join("a.zim"));
}

#[tokio::test]
async fn receive_into_subfolder_and_refuses_bad_id() {
    let n = serve_with("home", KINDS).await;
    pair_fixed(&n);
    put(&n.dir.path().join("models/chat/q.gguf"), b"model");
    let dest = tempfile::tempdir().unwrap();
    let mut it = item("chat/q.gguf", b"model");
    it.kind = "models".into();
    let got = receive::fetch_item(&conn(&n), &it, dest.path(), 0)
        .await
        .unwrap();
    assert_eq!(std::fs::read(got).unwrap(), b"model");
    // A peer that lists "../x" never makes us write outside dest.
    let mut bad = item("../x.zim", b"model");
    bad.kind = "books".into();
    let e = receive::fetch_item(&conn(&n), &bad, dest.path(), 0)
        .await
        .unwrap_err();
    assert!(matches!(e, ReceiveError::BadId), "{e:?}");
}

#[tokio::test]
async fn receive_stops_when_the_peer_sends_more_than_listed() {
    // A peer that streams without end, whatever the manifest said.
    let app = axum::Router::new().route(
        "/sync/item/books",
        axum::routing::get(|| async {
            axum::body::Body::from_stream(futures_util::stream::repeat_with(|| {
                Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![7u8; 64 * 1024]))
            }))
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let c = sign::Conn {
        client: reqwest::Client::new(),
        base: format!("http://{a}"),
        key: KEY,
        from: rustmad_sync::peer::Role::Joiner,
        offset: 0,
    };
    let dest = tempfile::tempdir().unwrap();
    let it = item("a.zim", b"ten bytes!");
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        receive::fetch_item(&c, &it, dest.path(), 0),
    )
    .await
    .expect("the receive must stop at the listed size");
    assert!(matches!(r, Err(ReceiveError::Hash)), "{r:?}");
    assert!(!dest.path().join("a.zim.part").exists());
    assert!(!dest.path().join("a.zim").exists());
}

/// A peer whose manifest pages never end; `full`: 1000 items a page, else 1.
async fn endless_manifest(full: bool, cursor_is_last: bool) -> rustmad_sync::sign::Conn {
    use axum::extract::Query;
    use std::collections::HashMap;
    let app = axum::Router::new().route(
        "/sync/manifest",
        axum::routing::get(move |Query(q): Query<HashMap<String, String>>| async move {
            let start: u64 = q.get("after").map(|a| a[1..].parse::<u64>().unwrap() + 1).unwrap_or(0);
            let n = if full { 1000 } else { 1 };
            let items: Vec<_> = (start..start + n)
                .map(|i| serde_json::json!({"kind": "books", "id": format!("b{i:012}"), "size": 1, "sha256": "00"}))
                .collect();
            let last = start + n - 1;
            let next = if cursor_is_last { format!("b{last:012}") } else { format!("b{:012}", last + 5) };
            axum::Json(serde_json::json!({"items": items, "next": next}))
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    rustmad_sync::sign::Conn {
        client: reqwest::Client::new(),
        base: format!("http://{a}"),
        key: KEY,
        from: rustmad_sync::peer::Role::Joiner,
        offset: 0,
    }
}

#[tokio::test]
async fn endless_manifest_stops_at_the_item_cap() {
    let c = endless_manifest(true, true).await;
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        rustmad_sync::receive::peer_items(&c, "books"),
    )
    .await
    .expect("must stop");
    assert!(r.unwrap_err().contains("too many"));
}

#[tokio::test]
async fn short_page_with_a_cursor_is_refused() {
    let c = endless_manifest(false, true).await;
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        rustmad_sync::receive::peer_items(&c, "books"),
    )
    .await
    .expect("must stop");
    assert!(r.unwrap_err().contains("bad page"));
}

#[tokio::test]
async fn cursor_past_the_last_item_is_refused() {
    let c = endless_manifest(true, false).await;
    let r = rustmad_sync::receive::peer_items(&c, "books").await;
    assert!(r.unwrap_err().contains("bad page"));
}

/// A peer that answers every manifest request with `body`.
async fn manifest_answering(body: String) -> rustmad_sync::sign::Conn {
    let app = axum::Router::new().route(
        "/sync/manifest",
        axum::routing::get(move || {
            let b = body.clone();
            async move { ([("content-type", "application/json")], b) }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    rustmad_sync::sign::Conn {
        client: reqwest::Client::new(),
        base: format!("http://{a}"),
        key: KEY,
        from: rustmad_sync::peer::Role::Joiner,
        offset: 0,
    }
}

fn items_json(kind: &str, n: usize) -> Vec<serde_json::Value> {
    (0..n)
        .map(|i| serde_json::json!({"kind": kind, "id": format!("b{i:012}"), "size": 1, "sha256": "00"}))
        .collect()
}

#[tokio::test]
async fn page_with_items_of_another_kind_is_refused() {
    let c = manifest_answering(
        serde_json::json!({"items": items_json("uploads", 3), "next": null}).to_string(),
    )
    .await;
    let r = rustmad_sync::receive::peer_items(&c, "books").await;
    assert!(r.unwrap_err().contains("bad page"));
}

#[tokio::test]
async fn oversized_last_page_is_refused() {
    let c = manifest_answering(
        serde_json::json!({"items": items_json("books", 1001), "next": null}).to_string(),
    )
    .await;
    let r = rustmad_sync::receive::peer_items(&c, "books").await;
    assert!(r.unwrap_err().contains("bad page"));
}

#[tokio::test]
async fn huge_page_body_is_refused() {
    let c = manifest_answering(format!(
        "{{\"items\": [], \"next\": null, \"pad\": \"{}\"}}",
        "x".repeat(8 << 20)
    ))
    .await;
    let r = rustmad_sync::receive::peer_items(&c, "books").await;
    assert!(r.unwrap_err().contains("too large"));
}

#[tokio::test]
async fn manifest_answers_hashing_while_a_big_kind_is_hashed() {
    // manifest_wait_secs = 0: the request never waits for the scan.
    let n = serve_with("home", &format!("manifest_wait_secs = 0\n{KINDS}")).await;
    pair_fixed(&n);
    put(&n.dir.path().join("library/a.zim"), &vec![7u8; 8 << 20]);
    let r = get_signed(&n.base, "/sync/manifest?kind=books").await;
    assert_eq!(r.status(), 503);
    let v: serde_json::Value = r.json().await.unwrap();
    assert_eq!(v["error"], "hashing");
    // The scan goes on without the request: the list comes later.
    let t = std::time::Instant::now();
    loop {
        let r = get_signed(&n.base, "/sync/manifest?kind=books").await;
        if r.status() == 200 {
            let v: serde_json::Value = r.json().await.unwrap();
            assert_eq!(v["items"][0]["id"], "a.zim");
            break;
        }
        assert_eq!(r.status(), 503);
        assert!(t.elapsed().as_secs() < 10, "no list");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn peer_items_waits_while_the_peer_hashes() {
    let n = serve_with("home", &format!("manifest_wait_secs = 0\n{KINDS}")).await;
    pair_fixed(&n);
    put(&n.dir.path().join("library/a.zim"), &vec![7u8; 8 << 20]);
    let items = receive::peer_items(&conn(&n), "books").await.unwrap();
    assert_eq!(items.len(), 1);
}
