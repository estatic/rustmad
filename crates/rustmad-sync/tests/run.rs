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

#[tokio::test]
async fn schedule_tick_starts_a_run_when_the_peer_answers() {
    let (a, _b) = two().await;
    assert_eq!(run::tick(&a.state).await, "started");
    wait_idle(&a).await;
}

#[tokio::test]
async fn schedule_tick_skips_an_unreachable_or_other_peer() {
    let a = serve_with("a", BOOKS).await;
    assert_eq!(run::tick(&a.state).await, "no peer");
    // A closed port: unreachable.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let p = Peer {
        name: "b".into(),
        url: format!("http://{dead}"),
        key: [7; 32],
        cert_sha256: None,
        paired_at: 1,
        role: Role::Issuer,
    };
    peer::save(&a.state.cfg.peer_file, &p).unwrap();
    assert_eq!(run::tick(&a.state).await, "unreachable");
    // Another rustmad node answers at the address (a new DHCP lease): not ours.
    let other = serve_with("someone-else", BOOKS).await;
    let p = Peer {
        url: other.base.clone(),
        ..p
    };
    peer::save(&a.state.cfg.peer_file, &p).unwrap();
    assert_eq!(run::tick(&a.state).await, "another node");
    assert_eq!(a.state.runner.progress().state, "idle");
}

#[tokio::test]
async fn cli_run_pulls_in_the_foreground() {
    let (_a, b) = two().await;
    put(&b, "z.zim", b"zz");
    // A third node, only on disk: a config file and a peer file pointing to b.
    let d = tempfile::tempdir().unwrap();
    let cfg = d.path().join("sync.toml");
    std::fs::write(
        &cfg,
        format!(
            "node_name = \"new\"\ntoken = \"{}\"\ndata_dir = \"{dir}/data\"\npeer_file = \"{dir}/data/peer.json\"\n[[kinds]]\nkind = \"books\"\ndir = \"{dir}/library\"\n",
            "t".repeat(32),
            dir = d.path().display()
        ),
    )
    .unwrap();
    let pf = Peer {
        name: "b".into(),
        url: b.base.clone(),
        key: [7; 32],
        cert_sha256: None,
        paired_at: 1,
        role: Role::Issuer,
    };
    std::fs::create_dir_all(d.path().join("data")).unwrap();
    peer::save(&d.path().join("data/peer.json"), &pf).unwrap();
    let code = rustmad_sync::cli::run(&cfg, Some(vec!["books".into()]), true).await;
    assert_eq!(code, 0);
    assert_eq!(
        std::fs::read(d.path().join("library/z.zim")).unwrap(),
        b"zz"
    );
    let code = rustmad_sync::cli::run(&cfg, Some(vec!["nope".into()]), true).await;
    assert_eq!(code, 1);
}

#[tokio::test]
async fn huge_listed_sizes_do_not_wrap_the_disk_check() {
    let big = u64::MAX / 2 + 1;
    let app = axum::Router::new()
        .route("/sync/ping", axum::routing::get(|| async { "{}" }))
        .route(
            "/sync/manifest",
            axum::routing::get(move || async move {
                axum::Json(serde_json::json!({"items": [
                    {"kind": "books", "id": "a.zim", "size": big, "sha256": "00"},
                    {"kind": "books", "id": "b.zim", "size": big, "sha256": "00"}
                ], "next": null}))
            }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let a = serve_with("a", BOOKS).await;
    let p = Peer {
        name: "b".into(),
        url: format!("http://{addr}"),
        key: [7; 32],
        cert_sha256: None,
        paired_at: 1,
        role: Role::Issuer,
    };
    peer::save(&a.state.cfg.peer_file, &p).unwrap();
    let r = run::run_once(&a.state, Some(vec!["books".into()]), false).await;
    assert!(r.error.as_deref().unwrap_or("").contains("disk"), "{r:?}");
    assert!(!a.state.runner.is_busy());
}

#[tokio::test]
async fn run_refused_while_another_process_holds_the_lock() {
    use fs4::fs_std::FileExt;
    let (a, _b) = two().await;
    let dir = &a.state.cfg.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let f = std::fs::File::create(dir.join("run.lock")).unwrap();
    assert!(f.try_lock_exclusive().unwrap());
    let r = run::run_once(&a.state, None, false).await;
    assert_eq!(r.error.as_deref(), Some("a sync run is busy"));
    assert!(a.state.runner.start(a.state.clone(), None, false).is_err());
    FileExt::unlock(&f).unwrap();
    let r = run::run_once(&a.state, None, false).await;
    assert_eq!(r.error, None, "{r:?}");
}

#[tokio::test]
async fn kinds_chosen_at_migration_stay_the_default() {
    let (a, b) = two().await;
    put(&b, "y.zim", b"yyy");
    run::save_default_kinds(&a.state.cfg.data_dir, Some(&["wiki".to_string()])).unwrap();
    let r = run::run_once(&a.state, None, false).await;
    assert!(r.kinds.iter().all(|k| k.kind != "books"), "{r:?}");
    assert!(!lib(&a).join("y.zim").exists());
    run::save_default_kinds(&a.state.cfg.data_dir, None).unwrap();
    let r = run::run_once(&a.state, None, false).await;
    assert_eq!(r.error, None, "{r:?}");
    assert!(lib(&a).join("y.zim").exists());
}

/// Two paired nodes with books and a core each; the embed models differ (books are adopted).
async fn two_with_cores(a_core: Option<&str>) -> (Node, Node, common::fake_core::Shared) {
    use common::fake_core::{self, CORE_TOKEN};
    let (ua, da) = fake_core::start("e", vec![]).await;
    let (ub, _db) = fake_core::start("f", vec![]).await;
    let ua = a_core.map(str::to_string).unwrap_or(ua);
    let core = |u: &str| format!("core_url = \"{u}\"\ncore_token = \"{CORE_TOKEN}\"\n{BOOKS}");
    let a = serve_with("a", &core(&ua)).await;
    let b = serve_with("b", &core(&ub)).await;
    let key = [7u8; 32];
    let mk = |name: &str, url: &str, role| Peer {
        name: name.into(),
        url: url.into(),
        key,
        cert_sha256: None,
        paired_at: 1,
        role,
    };
    peer::save(&a.state.cfg.peer_file, &mk("b", &b.base, Role::Issuer)).unwrap();
    peer::save(&b.state.cfg.peer_file, &mk("a", &a.base, Role::Joiner)).unwrap();
    (a, b, da)
}

#[tokio::test]
async fn books_pulled_without_the_index_step_are_still_adopted() {
    let (a, b, da) = two_with_cores(None).await;
    put(&b, "y.zim", b"yyy");
    let r = run::run_once(&a.state, Some(vec!["books".into()]), false).await;
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(da.lock().unwrap().adopted, [("y.zim".to_string(), false)]);
}

#[tokio::test]
async fn adopt_left_by_a_failed_index_step_is_done_by_the_next_run() {
    let (a, b, _) = two_with_cores(Some("http://127.0.0.1:9")).await;
    put(&b, "y.zim", b"yyy");
    let r = run::run_once(&a.state, None, false).await;
    assert!(
        r.error.as_deref().unwrap_or("").starts_with("index"),
        "{r:?}"
    );
    // The core is back: a new service on the same data.
    let (u, d) = common::fake_core::start("e", vec![]).await;
    let mut cfg = (*a.state.cfg).clone();
    cfg.core_url = u;
    let s = std::sync::Arc::new(rustmad_sync::AppState::new(cfg));
    let r = run::run_once(&s, None, false).await;
    assert_eq!(r.error, None, "{r:?}");
    assert_eq!(d.lock().unwrap().adopted, [("y.zim".to_string(), false)]);
}
