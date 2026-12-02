mod common;
use rustmad_fetch::config::Config;
use rustmad_fetch::queue::Queue;
use rustmad_fetch::runner::{Bus, Service};
use rustmad_fetch::task::Request;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct RecBus {
    states: Mutex<Vec<(String, String, Option<Value>)>>,
    events: Mutex<Vec<(String, Value)>>,
}

impl Bus for RecBus {
    fn task_state(&self, requester: &str, r: &str, body: Option<Value>) {
        self.states
            .lock()
            .unwrap()
            .push((requester.into(), r.into(), body));
    }
    fn event(&self, name: &str, data: Value) {
        self.events.lock().unwrap().push((name.into(), data));
    }
}

impl RecBus {
    /// States of `r` in order.
    fn of(&self, r: &str) -> Vec<String> {
        self.states
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, x, _)| x == r)
            .filter_map(|(_, _, b)| b.as_ref().map(|b| b["state"].as_str().unwrap().to_string()))
            .collect()
    }
    fn last(&self, r: &str) -> Option<Value> {
        self.states
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(_, x, _)| x == r)
            .and_then(|(_, _, b)| b.clone())
    }
    /// Position of the first `state` message of `r` in the whole log.
    fn pos(&self, r: &str, state: &str) -> Option<usize> {
        self.states
            .lock()
            .unwrap()
            .iter()
            .position(|(_, x, b)| x == r && b.as_ref().is_some_and(|b| b["state"] == state))
    }
}

async fn wait(what: &str, ok: impl Fn() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(10), "timeout: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Env {
    svc: Arc<Service>,
    bus: Arc<RecBus>,
    root: tempfile::TempDir,
    _state: tempfile::TempDir,
    srv: common::Server,
    _files: tempfile::TempDir,
}

async fn env(turn_timeout: Duration) -> Env {
    let files = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("a.bin"), common::bytes(200_000)).unwrap();
    std::fs::write(files.path().join("b.bin"), common::bytes(100_000)).unwrap();
    let srv = common::serve(files.path()).await;
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut cfg = Config::parse("").unwrap();
    cfg.root = root.path().to_path_buf();
    cfg.state_dir = state.path().to_path_buf();
    let bus = Arc::new(RecBus::default());
    let q = Queue::open(state.path()).unwrap();
    let svc = Service::new(Arc::new(cfg), q, bus.clone()).with_turn_timeout(turn_timeout);
    tokio::spawn(svc.clone().run());
    Env {
        svc,
        bus,
        root,
        _state: state,
        srv,
        _files: files,
    }
}

fn dl(e: &Env, r: &str, file: &str) -> Request {
    Request::Download {
        r#ref: r.into(),
        url: format!("{}/{file}", e.srv.base),
        dest: format!("d/{file}"),
        label: Some(file.into()),
    }
}

fn turn(r: &str) -> Request {
    Request::Turn {
        r#ref: r.into(),
        label: "tiles".into(),
        bytes: Some(1000),
    }
}

#[tokio::test]
async fn one_at_a_time() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", dl(&e, "slow", "slow"));
    e.svc.handle("maps", dl(&e, "a", "a.bin"));
    wait("slow running", || e.bus.pos("slow", "running").is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(e.bus.pos("a", "running"), None, "a waits for slow");
    let id = e
        .svc
        .snapshot()
        .iter()
        .find(|t| t.r#ref == "slow")
        .unwrap()
        .id;
    assert!(e.svc.cancel(id));
    wait("a done", || {
        e.bus.of("a").last().map(String::as_str) == Some("done")
    })
    .await;
    assert!(e.bus.pos("slow", "cancelled").unwrap() < e.bus.pos("a", "running").unwrap());
}

#[tokio::test]
async fn done_message_has_dest_and_bytes() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", dl(&e, "a", "a.bin"));
    wait("a done", || {
        e.bus.of("a").last().map(String::as_str) == Some("done")
    })
    .await;
    let m = e.bus.last("a").unwrap();
    assert_eq!(m["dest"], "d/a.bin");
    assert_eq!(m["bytes"], 200_000);
    assert_eq!(
        std::fs::read(e.root.path().join("maps/d/a.bin"))
            .unwrap()
            .len(),
        200_000
    );
    assert_eq!(e.bus.of("a"), vec!["queued", "running", "done"]);
}

#[tokio::test]
async fn bad_dest_fails_not_panics() {
    let e = env(Duration::from_secs(600)).await;
    std::fs::create_dir_all(e.root.path().join("maps")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/tmp", e.root.path().join("maps/d")).unwrap();
    e.svc.handle("maps", dl(&e, "a", "a.bin"));
    wait("a failed", || {
        e.bus.of("a").last().map(String::as_str) == Some("failed")
    })
    .await;
}

#[tokio::test]
async fn turn_granted_after_download_and_released() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", dl(&e, "a", "a.bin"));
    e.svc.handle("maps", turn("t"));
    wait("turn", || e.bus.pos("t", "turn").is_some()).await;
    assert!(e.bus.pos("a", "done").unwrap() < e.bus.pos("t", "turn").unwrap());
    e.svc.handle(
        "maps",
        Request::Progress {
            r#ref: "t".into(),
            done: 500,
            total: Some(1000),
        },
    );
    e.svc.handle(
        "maps",
        Request::Release {
            r#ref: "t".into(),
            ok: true,
        },
    );
    wait("t done", || {
        e.bus.of("t").last().map(String::as_str) == Some("done")
    })
    .await;
    // The next task starts after the release.
    e.svc.handle("maps", dl(&e, "b", "b.bin"));
    wait("b done", || {
        e.bus.of("b").last().map(String::as_str) == Some("done")
    })
    .await;
}

#[tokio::test]
async fn turn_offline_fails_and_next_starts() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", turn("t"));
    e.svc.handle("wiki", dl(&e, "b", "b.bin"));
    wait("turn", || e.bus.pos("t", "turn").is_some()).await;
    e.svc.requester_offline("maps");
    wait("t failed", || {
        e.bus.of("t").last().map(String::as_str) == Some("failed")
    })
    .await;
    wait("b done", || {
        e.bus.of("b").last().map(String::as_str) == Some("done")
    })
    .await;
}

#[tokio::test]
async fn turn_for_offline_requester_fails_at_once() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.requester_offline("maps");
    e.svc.handle("maps", turn("t"));
    wait("t failed", || {
        e.bus.of("t").last().map(String::as_str) == Some("failed")
    })
    .await;
    e.svc.requester_online("maps");
    e.svc.handle("maps", turn("t2"));
    wait("t2 turn", || e.bus.pos("t2", "turn").is_some()).await;
}

#[tokio::test]
async fn turn_idle_timeout() {
    let e = env(Duration::from_millis(200)).await;
    e.svc.handle("maps", turn("t"));
    wait("t failed", || {
        e.bus.of("t").last().map(String::as_str) == Some("failed")
    })
    .await;
    let m = e.bus.last("t").unwrap();
    assert!(m["reason"].as_str().unwrap().contains("progress"), "{m}");
}

#[tokio::test]
async fn cancel_running_download() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", dl(&e, "s", "slow"));
    wait("running", || e.bus.pos("s", "running").is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    e.svc.handle("maps", Request::Cancel { r#ref: "s".into() });
    wait("cancelled", || {
        e.bus.of("s").last().map(String::as_str) == Some("cancelled")
    })
    .await;
    assert!(!e.root.path().join("maps/d/slow.part").exists());
    assert!(!e.root.path().join("maps/d/slow").exists());
}

#[tokio::test]
async fn cancel_queued_task() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", dl(&e, "s", "slow"));
    e.svc.handle("maps", dl(&e, "a", "a.bin"));
    e.svc.handle("maps", Request::Cancel { r#ref: "a".into() });
    wait("a cancelled", || {
        e.bus.of("a").last().map(String::as_str) == Some("cancelled")
    })
    .await;
    let id = e.svc.snapshot().iter().find(|t| t.r#ref == "s").unwrap().id;
    e.svc.cancel(id);
}

#[tokio::test]
async fn progress_event_has_percent_and_eta() {
    let e = env(Duration::from_secs(600)).await;
    e.svc.handle("maps", dl(&e, "s", "slow"));
    wait("progress", || {
        e.bus
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|(n, d)| n == "progress" && d["ref"] == "s" && d["done"].as_u64().unwrap_or(0) > 0)
    })
    .await;
    let d = e
        .bus
        .events
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(n, _)| n == "progress")
        .unwrap()
        .1
        .clone();
    assert_eq!(d["total"], 600_000);
    assert_eq!(d["requester"], "maps");
    assert!(d["percent"].as_f64().unwrap() > 0.0);
    assert!(d["eta_secs"].as_u64().is_some(), "{d}");
    let id = e.svc.snapshot().iter().find(|t| t.r#ref == "s").unwrap().id;
    e.svc.cancel(id);
}
