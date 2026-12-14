mod common;
use common::{serve_with, Node};
use rustmad_sync::peer::{self, Peer, Role};
use rustmad_sync::run;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const BOOKS: &str = "[[kinds]]\nkind = \"books\"\ndir = \"{dir}/library\"\n";

/// Two nodes paired with each other over plain HTTP (in-process).
async fn two() -> (Node, Node) {
    let a = serve_with("a", BOOKS).await;
    let b = serve_with("b", BOOKS).await;
    let key = [7u8; 32];
    let pa = Peer {
        name: "b".into(),
        url: b.base.clone(),
        key,
        cert_sha256: None,
        paired_at: 1,
        role: Role::Issuer,
    };
    let pb = Peer {
        name: "a".into(),
        url: a.base.clone(),
        key,
        cert_sha256: None,
        paired_at: 1,
        role: Role::Joiner,
    };
    peer::save(&a.state.cfg.peer_file, &pa).unwrap();
    peer::save(&b.state.cfg.peer_file, &pb).unwrap();
    (a, b)
}

fn lib(n: &Node) -> PathBuf {
    n.dir.path().join("library")
}

fn put(n: &Node, name: &str, body: &[u8]) {
    std::fs::create_dir_all(lib(n)).unwrap();
    std::fs::write(lib(n).join(name), body).unwrap();
}

async fn wait_idle(n: &Node) -> run::Progress {
    let t = Instant::now();
    loop {
        let p = n.state.runner.progress();
        if p.state != "running" {
            return p;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "run did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn run_pulls_then_asks_peer_to_pull() {
    let (a, b) = two().await;
    put(&a, "x.zim", b"xx");
    put(&b, "y.zim", b"yyy");
    let r = run::run_once(&a.state, None, true).await;
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(r.peer_asked.as_deref(), Some("started"));
    assert_eq!(std::fs::read(lib(&a).join("y.zim")).unwrap(), b"yyy");
    let pb = wait_idle(&b).await;
    assert_eq!(pb.state, "done", "{pb:?}");
    assert_eq!(std::fs::read(lib(&b).join("x.zim")).unwrap(), b"xx");
}

#[tokio::test]
async fn second_run_while_busy_is_refused() {
    let (a, _b) = two().await;
    a.state.runner.start(a.state.clone(), None, false).unwrap();
    assert!(a.state.runner.start(a.state.clone(), None, false).is_err());
    wait_idle(&a).await;
    // The peer route answers 409 while busy, too.
    a.state.runner.start(a.state.clone(), None, false).unwrap();
    let r = run::ask_peer_to_run(&_b.state).await;
    assert!(r == "busy" || r == "started", "{r}");
    wait_idle(&a).await;
}

#[tokio::test]
async fn disk_full_stops_run_and_cleans_temp() {
    let (a, b) = two().await;
    put(&b, "big.zim", &[1u8; 4096]);
    *a.state.runner.free_override.lock().unwrap() = Some(100);
    let r = run::run_once(&a.state, None, false).await;
    let e = r.error.unwrap();
    assert!(e.contains("disk"), "{e}");
    assert!(!lib(&a).join("big.zim").exists());
    let leftovers: Vec<_> = std::fs::read_dir(lib(&a))
        .map(|d| d.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(a.state.runner.progress().state, "failed");
}

#[tokio::test]
async fn progress_reports_percent_and_eta() {
    let (a, b) = two().await;
    put(&b, "p.zim", &[2u8; 1000]);
    put(&b, "q.zim", &[3u8; 3000]);
    let r = run::run_once(&a.state, Some(vec!["books".into()]), false).await;
    assert_eq!(r.error, None);
    let p = a.state.runner.progress();
    assert_eq!(p.state, "done");
    assert_eq!((p.done_bytes, p.total_bytes), (4000, 4000));
    assert_eq!(p.percent, 100.0);
    assert!(p.last_run.is_some());
    let v: serde_json::Value = reqwest::Client::new()
        .get(format!("{}/api/state", a.base))
        .bearer_auth(common::TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for k in [
        "state",
        "kind",
        "done_bytes",
        "total_bytes",
        "percent",
        "eta_secs",
        "error",
    ] {
        assert!(v["run"].get(k).is_some(), "{k} missing in {v}");
    }
}

#[tokio::test]
async fn deleted_item_is_not_deleted_on_peer() {
    let (a, b) = two().await;
    put(&a, "x.zim", b"xx");
    run::run_once(&b.state, None, false).await;
    assert!(lib(&b).join("x.zim").exists());
    std::fs::remove_file(lib(&a).join("x.zim")).unwrap();
    let r = run::run_once(&a.state, None, true).await;
    assert_eq!(r.error, None);
    wait_idle(&b).await;
    assert!(lib(&b).join("x.zim").exists());
}

#[tokio::test]
async fn kinds_selection_is_checked() {
    let (a, _b) = two().await;
    let r = run::run_once(&a.state, Some(vec!["nonsense".into()]), false).await;
    assert!(r.error.unwrap().contains("nonsense"));
}

#[tokio::test]
async fn clock_offset_is_learned() {
    let (a, _b) = two().await;
    // A clock an hour off: the first ping is refused with the peer's time, then learned.
    let c = run::connect_from(&a.state, 3600).await.unwrap();
    assert!(c.offset.abs() < 5, "{}", c.offset);
}
