//! ZIM downloads through the fetch queue: space check, requests, index after download,
//! and the core bus feeding the fetch client.

use rustmad_component::fetch::{FetchClient, Outbox};
use rustmad_core::components::bus::{handle_publish, Components};
use rustmad_core::components::registry::Registry;
use rustmad_core::files::{FileState, FileStore};
use rustmad_core::zim_download::{plan, Downloads, Pick, PlanError, MARGIN};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Rec(Mutex<Vec<Value>>);
impl Outbox for Rec {
    fn send(&self, body: Value) -> Result<(), String> {
        self.0.lock().unwrap().push(body);
        Ok(())
    }
}

fn dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "rustmad-zimdl-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("library")).unwrap();
    d
}

fn pick(file: &str, size: u64) -> Pick {
    Pick {
        url: format!("https://download.kiwix.org/zim/x/{file}"),
        file: file.into(),
        size,
        title: format!("T {file}"),
    }
}

fn online(rec: Arc<Rec>) -> Arc<FetchClient> {
    let c = FetchClient::new("core", rec);
    c.set_online(true);
    c
}

#[test]
fn plan_refuses_when_space_is_short() {
    let p = [pick("a_2026-01.zim", 100), pick("b_2026-01.zim", 50)];
    match plan(&p, &[], 150 + MARGIN - 1) {
        Err(PlanError::NoSpace { short }) => assert_eq!(short, 1),
        other => panic!("{other:?}"),
    }
}

#[test]
fn plan_accepts_with_margin() {
    let p = [pick("a_2026-01.zim", 100)];
    assert_eq!(plan(&p, &[], 100 + MARGIN).unwrap().len(), 1);
}

#[test]
fn existing_and_duplicate_files_are_skipped() {
    let p = [
        pick("a_2026-01.zim", 100),
        pick("a_2026-01.zim", 100),
        pick("have_2026-01.zim", 100),
    ];
    let out = plan(&p, &["have_2026-01.zim".to_string()], 100 + MARGIN).unwrap();
    let files: Vec<&str> = out.iter().map(|p| p.file.as_str()).collect();
    assert_eq!(files, ["a_2026-01.zim"]);
}

#[test]
fn bad_file_name_is_refused() {
    let mut p = pick("a_2026-01.zim", 1);
    p.file = "../a.zim".into();
    assert!(matches!(
        plan(&[p], &[], u64::MAX),
        Err(PlanError::BadFile(_))
    ));
    let mut p = pick("a_2026-01.zim", 1);
    p.url = "ftp://h/a_2026-01.zim".into();
    assert!(matches!(
        plan(&[p], &[], u64::MAX),
        Err(PlanError::BadFile(_))
    ));
}

#[test]
fn start_sends_one_request_per_file() {
    let rec = Arc::new(Rec::default());
    let d = Downloads::new(dir("start"), online(rec.clone()));
    let refs = d
        .start(
            vec![pick("a_2026-01.zim", 1), pick("b_2026-01.zim", 1)],
            false,
            &[],
            u64::MAX,
        )
        .unwrap();
    assert_eq!(refs, ["zim:a_2026-01", "zim:b_2026-01"]);
    let sent = rec.0.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["op"], "download");
    assert_eq!(sent[0]["ref"], "zim:a_2026-01");
    assert_eq!(sent[0]["dest"], "library/a_2026-01.zim");
    assert_eq!(
        sent[0]["url"],
        "https://download.kiwix.org/zim/x/a_2026-01.zim"
    );
    assert_eq!(sent[0]["label"], "T a_2026-01.zim");
    let q = d.queue();
    assert_eq!(q.len(), 2);
    assert_eq!(q[0].title, "T a_2026-01.zim");
}

#[test]
fn long_names_get_a_short_ref() {
    let rec = Arc::new(Rec::default());
    let d = Downloads::new(dir("long"), online(rec));
    let long = format!("{}_2026-01.zim", "x".repeat(120));
    let refs = d.start(vec![pick(&long, 1)], false, &[], u64::MAX).unwrap();
    assert!(
        refs[0].len() <= 96 && refs[0].starts_with("zim:"),
        "{}",
        refs[0]
    );
}

#[test]
fn offline_fetch_refuses_start() {
    let d = Downloads::new(dir("off"), FetchClient::offline("core"));
    assert!(matches!(
        d.start(vec![pick("a_2026-01.zim", 1)], false, &[], u64::MAX),
        Err(PlanError::FetchOffline)
    ));
}

#[test]
fn index_flag_survives_restart() {
    let base = dir("restart");
    let lib = base.join("library");
    let files = FileStore::new(lib.clone(), base.join("files.json"));
    let rec = Arc::new(Rec::default());
    Downloads::new(base.clone(), online(rec.clone()))
        .start(
            vec![pick("a_2026-01.zim", 1), pick("b_2026-01.zim", 1)],
            true,
            &[],
            u64::MAX,
        )
        .unwrap();
    // Core restarts; fetch finishes both files.
    std::fs::write(lib.join("a_2026-01.zim"), b"zim").unwrap();
    let fetch = online(rec);
    fetch.on_task("zim:a_2026-01", br#"{"state":"done"}"#);
    fetch.on_task("zim:b_2026-01", br#"{"state":"failed","reason":"404"}"#);
    let d = Downloads::new(base, fetch);
    d.poll(&files);
    let a = files.get("a_2026-01.zim").unwrap();
    assert_eq!(a.state, FileState::New);
    assert!(a.force_index);
    let q = d.queue();
    let a = q.iter().find(|i| i.r#ref == "zim:a_2026-01").unwrap();
    assert_eq!(a.state, "done");
    // A finished download reads as complete (100 %), not as 0 bytes.
    assert_eq!(a.done, a.total);
    assert!(a.total.is_some());
    let b = q.iter().find(|i| i.r#ref == "zim:b_2026-01").unwrap();
    assert_eq!(b.state, "failed");
    assert_eq!(b.reason.as_deref(), Some("404"));
}

#[test]
fn without_index_flag_file_is_new_but_not_forced() {
    let base = dir("noindex");
    let lib = base.join("library");
    let files = FileStore::new(lib.clone(), base.join("files.json"));
    let fetch = online(Arc::new(Rec::default()));
    let d = Downloads::new(base, fetch.clone());
    d.start(vec![pick("a_2026-01.zim", 1)], false, &[], u64::MAX)
        .unwrap();
    std::fs::write(lib.join("a_2026-01.zim"), b"zim").unwrap();
    fetch.on_task("zim:a_2026-01", br#"{"state":"done"}"#);
    d.poll(&files);
    let a = files.get("a_2026-01.zim").unwrap();
    assert_eq!(a.state, FileState::New);
    assert!(!a.force_index);
}

#[test]
fn cancel_sends_cancel_op() {
    let rec = Arc::new(Rec::default());
    let d = Downloads::new(dir("cancel"), online(rec.clone()));
    d.start(vec![pick("a_2026-01.zim", 1)], false, &[], u64::MAX)
        .unwrap();
    d.cancel("zim:a_2026-01").unwrap();
    assert!(d.cancel("zim:other").is_err());
    let sent = rec.0.lock().unwrap();
    assert_eq!(
        sent.last().unwrap(),
        &json!({"op": "cancel", "ref": "zim:a_2026-01"})
    );
}

#[test]
fn bus_feeds_the_fetch_client() {
    let d = dir("bus");
    let f = d.join("components.toml");
    std::fs::write(&f, "").unwrap();
    let c = Components::new(Registry::load(&f, &d.join("components.json")).unwrap());
    let fetch = c.fetch();
    assert_eq!(fetch.requester(), "core");
    assert!(!fetch.is_online());
    handle_publish(&c, "rustmad/components/fetch/status", b"online");
    assert!(fetch.is_online());
    handle_publish(
        &c,
        "rustmad/fetch/tasks/core/zim:a",
        br#"{"state":"running"}"#,
    );
    assert_eq!(fetch.state("zim:a").as_deref(), Some("running"));
    handle_publish(
        &c,
        "rustmad/fetch/tasks/maps/zim:b",
        br#"{"state":"running"}"#,
    );
    assert_eq!(fetch.state("zim:b"), None);
    handle_publish(
        &c,
        "rustmad/fetch/events/progress",
        br#"{"ts":1,"data":{"requester":"core","ref":"zim:a","done":3,"total":9}}"#,
    );
    assert_eq!(fetch.progress("zim:a"), Some((3, Some(9))));
}

#[test]
fn bus_ignores_oversized_fetch_messages() {
    let d = dir("busbig");
    let f = d.join("components.toml");
    std::fs::write(&f, "").unwrap();
    let c = Components::new(Registry::load(&f, &d.join("components.json")).unwrap());
    let fetch = c.fetch();
    let big = format!(r#"{{"state":"running","reason":"{}"}}"#, "x".repeat(70_000));
    handle_publish(&c, "rustmad/fetch/tasks/core/zim:a", big.as_bytes());
    assert_eq!(fetch.state("zim:a"), None);
    let long_ref = format!("rustmad/fetch/tasks/core/{}", "r".repeat(200));
    handle_publish(&c, &long_ref, br#"{"state":"running"}"#);
    assert_eq!(fetch.state(&"r".repeat(200)), None);
    let big = format!(
        r#"{{"ts":1,"data":{{"requester":"core","ref":"zim:a","done":1,"pad":"{}"}}}}"#,
        "x".repeat(70_000)
    );
    handle_publish(&c, "rustmad/fetch/events/progress", big.as_bytes());
    assert_eq!(fetch.progress("zim:a"), None);
}
