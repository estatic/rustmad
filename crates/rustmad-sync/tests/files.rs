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
    let items = manifest::scan("maps", &lib, &d.path().join("c.json")).unwrap();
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
