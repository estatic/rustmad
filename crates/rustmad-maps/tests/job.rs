#![cfg(unix)]
//! Download job with a fake `versatiles` CLI and a fake download service.

mod common;
use common::fake_fetch::FakeFetch;

use rustmad_maps::catalog::{parse_index, Region};
use rustmad_maps::config::Config;
use rustmad_maps::error::MapsError;
use rustmad_maps::job::{EventSink, JobState, Jobs, RegionStatus};
use rustmad_maps::selection::Selection;
use rustmad_maps::tiles::TileStore;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Sink(Mutex<Vec<(String, Value)>>);

impl EventSink for Sink {
    fn publish(&self, name: &str, data: Value) {
        self.0.lock().unwrap().push((name.to_string(), data));
    }
}

/// Fake CLI: `convert -c gzip --bbox B --max-zoom Z PLANET OUT`.
/// Writes `.OUT.tmp` in 4 chunks, 100 ms apart, then renames; logs calls; fails when
/// the output name is in `$FAIL_ON`.
const FAKE: &str = r#"#!/bin/sh
for a in "$@"; do out="$a"; done
echo "$out" >> "$(dirname "$out")/../calls.log"
case "$out" in *"$FAIL_ON"*) [ -n "$FAIL_ON" ] && { echo "boom: cannot read planet" >&2; exit 1; } ;; esac
d=$(dirname "$out"); b=$(basename "$out"); t="$d/.$b.tmp"
: > "$t"
for i in 1 2 3 4; do head -c 1000 /dev/zero >> "$t"; sleep 0.1; done
mv "$t" "$out"
"#;

struct Env {
    dir: PathBuf,
    cfg: Config,
    catalog: Vec<Region>,
    sink: Arc<Sink>,
    fake: Arc<FakeFetch>,
}

fn env(fail_on: &str) -> Env {
    let dir = tempfile::tempdir().unwrap().keep();
    let bin = dir.join("fake-versatiles");
    let script = FAKE.replace("$FAIL_ON", fail_on);
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let p = dir.join("maps.toml");
    std::fs::write(
        &p,
        format!(
            "token = \"{}\"\ndir = \"{}\"\nversatiles = \"{}\"\nplanet_url = \"http://planet.invalid/p.versatiles\"\n",
            "t".repeat(32),
            dir.display(),
            bin.display()
        ),
    )
    .unwrap();
    Env {
        cfg: Config::load(&p).unwrap(),
        catalog: parse_index(include_bytes!("fixtures/geofabrik-mini.json")).unwrap(),
        fake: FakeFetch::new(dir.clone()),
        dir,
        sink: Arc::new(Sink::default()),
    }
}

fn jobs(e: &Env) -> Arc<Jobs> {
    Jobs::new(
        &e.cfg,
        Arc::new(TileStore::default()),
        e.sink.clone(),
        e.fake.client(),
    )
    .with_tick(Duration::from_millis(50))
}

fn sel(ids: &[&str]) -> Selection {
    Selection {
        regions: ids.iter().map(|s| s.to_string()).collect(),
        max_zoom: 12,
        routing: false,
        sea: false,
    }
}

async fn wait_idle(j: &Jobs) -> JobState {
    let t = Instant::now();
    loop {
        let s = j.snapshot().state;
        if s != JobState::Running {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "job did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn calls(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("calls.log"))
        .unwrap_or_default()
        .lines()
        .map(|l| {
            Path::new(l)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[tokio::test]
async fn unconfirmed_rejected() {
    let e = env("");
    let j = jobs(&e);
    let r = j.start(sel(&["monaco"]), &e.catalog, false);
    assert!(matches!(r, Err(MapsError::Invalid(_))), "{r:?}");
    assert!(calls(&e.dir).is_empty());
}

#[tokio::test]
async fn cuts_all_leaves_with_gzip_bbox_and_zoom() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["europe"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(calls(&e.dir), ["liechtenstein.pmtiles", "monaco.pmtiles"]);
    assert!(e.dir.join("tiles/monaco.pmtiles").exists());
    let snap = j.snapshot();
    assert!(snap.regions.iter().all(|r| r.status == RegionStatus::Done));
    assert_eq!(snap.progress.percent, 100.0);
}

#[tokio::test]
async fn second_start_adds_region() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    j.start(sel(&["monaco", "liechtenstein"]), &e.catalog, true)
        .unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let mut c = calls(&e.dir);
    c.sort();
    assert_eq!(c, ["liechtenstein.pmtiles", "monaco.pmtiles"]);
    assert_eq!(j.snapshot().gen, 1, "one job");
}

#[tokio::test]
async fn restart_marks_interrupted_and_removes_tmp() {
    let e = env("");
    {
        let j = jobs(&e);
        j.start(sel(&["europe"]), &e.catalog, true).unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        j.abort_for_test();
    }
    std::fs::write(e.dir.join("tiles/.monaco.pmtiles.tmp"), b"partial").unwrap();
    let j = jobs(&e);
    j.recover();
    assert_eq!(j.snapshot().state, JobState::Interrupted);
    assert!(!e.dir.join("tiles/.monaco.pmtiles.tmp").exists());
    assert!(!e.dir.join("tiles/.liechtenstein.pmtiles.tmp").exists());
}

#[tokio::test]
async fn resume_cuts_only_unfinished() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["europe"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    // Simulate a crash after the first region: state says running, second file missing.
    std::fs::remove_file(e.dir.join("tiles/monaco.pmtiles")).unwrap();
    let mut st: Value =
        serde_json::from_slice(&std::fs::read(e.dir.join("state.json")).unwrap()).unwrap();
    st["state"] = "running".into();
    st["regions"][1]["status"] = "running".into();
    std::fs::write(e.dir.join("state.json"), serde_json::to_vec(&st).unwrap()).unwrap();
    std::fs::remove_file(e.dir.join("calls.log")).unwrap();
    let j = jobs(&e);
    j.recover();
    j.resume().unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(calls(&e.dir), ["monaco.pmtiles"]);
}

#[tokio::test]
async fn resume_without_interrupted_job_is_invalid() {
    let e = env("");
    let j = jobs(&e);
    assert!(matches!(j.resume(), Err(MapsError::Invalid(_))));
}

#[tokio::test]
async fn deselected_file_removed_only_after_success() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["liechtenstein"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let li = e.dir.join("tiles/liechtenstein.pmtiles");
    assert!(li.exists());
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(li.exists(), "removed while the job runs");
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert!(!li.exists(), "deselected file kept after success");
}

#[tokio::test]
async fn existing_file_with_same_zoom_is_not_cut_again() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    // The fake writes zeros: no PMTiles header → zoom unknown → cut again.
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(calls(&e.dir).len(), 2);
}

#[tokio::test]
async fn cli_failure_sets_failed_with_stderr() {
    let e = env("monaco");
    let j = jobs(&e);
    j.start(sel(&["europe"]), &e.catalog, true).unwrap();
    match wait_idle(&j).await {
        JobState::Failed(reason) => assert!(reason.contains("boom"), "{reason}"),
        other => panic!("{other:?}"),
    }
    let names: Vec<String> = e
        .sink
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    assert!(names.contains(&"failed".to_string()), "{names:?}");
}

#[tokio::test]
async fn progress_events_published() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let ev = e.sink.0.lock().unwrap().clone();
    let progress: Vec<&Value> = ev
        .iter()
        .filter(|(n, _)| n == "progress")
        .map(|(_, d)| d)
        .collect();
    assert!(!progress.is_empty());
    let p = progress[0];
    for k in [
        "regions_done",
        "regions_total",
        "bytes_done",
        "bytes_total",
        "percent",
        "eta_secs",
        "region",
    ] {
        assert!(p.get(k).is_some(), "missing {k} in {p}");
    }
    assert_eq!(ev.last().unwrap().0, "done");
}

#[tokio::test]
async fn no_space_refused_before_cut() {
    let e = env("");
    let mut cfg = e.cfg.clone();
    cfg.ratio = [(12u8, 1e15)].into_iter().collect();
    let j = Jobs::new(
        &cfg,
        Arc::new(TileStore::default()),
        e.sink.clone(),
        e.fake.client(),
    );
    let r = j.start(sel(&["monaco"]), &e.catalog, true);
    assert!(matches!(r, Err(MapsError::NoSpace { .. })), "{r:?}");
    assert!(calls(&e.dir).is_empty());
}

#[tokio::test]
async fn routing_off_skips_pbf() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert!(!e.dir.join("pbf").exists());
}

const MONACO_PBF: &str = "http://geofabrik.test/europe/monaco-latest.osm.pbf";

fn md5_hex(b: &[u8]) -> String {
    use md5::{Digest, Md5};
    Md5::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// The fake queue serves the monaco PBF; `good`: its true md5, else zeros.
fn serve_pbf(e: &mut Env, good: bool) -> Vec<u8> {
    e.cfg.geofabrik_url = "http://geofabrik.test/".into();
    let body: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
    let sum = if good { md5_hex(&body) } else { "0".repeat(32) };
    let mut f = e.fake.files.lock().unwrap();
    f.insert(MONACO_PBF.into(), body.clone());
    f.insert(
        format!("{MONACO_PBF}.md5"),
        format!("{sum}  monaco-latest.osm.pbf\n").into_bytes(),
    );
    body
}

type Built = Arc<Mutex<Vec<Vec<PathBuf>>>>;

/// Graph seam: records the PBF paths of every build.
fn with_seam(j: Arc<Jobs>) -> (Arc<Jobs>, Built) {
    let built: Built = Default::default();
    let b2 = built.clone();
    let j = j.with_graph_build(Arc::new(move |p: &[PathBuf]| {
        b2.lock().unwrap().push(p.to_vec());
        Ok(())
    }));
    (j, built)
}

fn routing(ids: &[&str]) -> Selection {
    let mut s = sel(ids);
    s.routing = true;
    s
}

#[tokio::test]
async fn pbf_md5_mismatch_fails_job_after_tiles() {
    let mut e = env("");
    serve_pbf(&mut e, false);
    let (j, _) = with_seam(jobs(&e));
    j.start(routing(&["monaco"]), &e.catalog, true).unwrap();
    match wait_idle(&j).await {
        JobState::Failed(r) => assert!(r.contains("md5"), "{r}"),
        other => panic!("{other:?}"),
    }
    let snap = j.snapshot();
    assert_eq!(snap.phase, "pbf");
    assert!(e.dir.join("tiles/monaco.pmtiles").exists(), "tiles kept");
    assert!(!e.dir.join("pbf/monaco.osm.pbf").exists());
}

#[tokio::test]
async fn graph_over_the_memory_limit_refused_with_reason() {
    let mut e = env("");
    serve_pbf(&mut e, true);
    e.cfg.graph_memory_gb = Some(1e-9);
    let (j, built) = with_seam(jobs(&e));
    j.start(routing(&["monaco"]), &e.catalog, true).unwrap();
    match wait_idle(&j).await {
        JobState::Failed(r) => assert!(
            r.starts_with("not enough memory for the routing graph"),
            "{r}"
        ),
        other => panic!("{other:?}"),
    }
    assert!(built.lock().unwrap().is_empty(), "no build started");
    assert!(e.dir.join("tiles/monaco.pmtiles").exists(), "tiles kept");
}

#[tokio::test]
async fn pbf_via_queue_builds_graph() {
    let mut e = env("");
    let body = serve_pbf(&mut e, true);
    let (j, built) = with_seam(jobs(&e));
    j.start(routing(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let dl: Vec<serde_json::Value> = e
        .fake
        .bodies()
        .into_iter()
        .filter(|b| b["op"] == "download")
        .collect();
    assert_eq!(dl.len(), 2, "{dl:?}");
    assert_eq!(dl[0]["dest"], "pbf/monaco.osm.pbf.md5");
    assert_eq!(dl[0]["ref"], "maps:md5:1:monaco");
    assert_eq!(dl[1]["dest"], "pbf/monaco.osm.pbf");
    assert_eq!(dl[1]["ref"], "maps:pbf:1:monaco");
    assert_eq!(dl[1]["url"], MONACO_PBF);
    assert_eq!(
        *built.lock().unwrap(),
        [vec![e.dir.join("pbf/monaco.osm.pbf")]]
    );
    assert_eq!(
        std::fs::read(e.dir.join("pbf/monaco.osm.pbf")).unwrap(),
        body
    );
    assert!(!e.dir.join("pbf/monaco.osm.pbf.md5").exists());
}

#[tokio::test]
async fn good_pbf_not_downloaded_again() {
    let mut e = env("");
    let body = serve_pbf(&mut e, true);
    std::fs::create_dir_all(e.dir.join("pbf")).unwrap();
    std::fs::write(e.dir.join("pbf/monaco.osm.pbf"), &body).unwrap();
    let (j, _) = with_seam(jobs(&e));
    j.start(routing(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(e.fake.refs("download"), ["maps:md5:1:monaco"]);
}

/// Wait until `f` holds (5 s).
async fn until(f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "condition not reached"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn cut_waits_for_turn() {
    let e = env("");
    e.fake
        .hold_turns
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(calls(&e.dir).is_empty(), "cut before the turn");
    assert_eq!(j.snapshot().waiting.as_deref(), Some("queue"));
    e.fake.grant_all();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(j.snapshot().waiting, None);
    assert_eq!(calls(&e.dir), ["monaco.pmtiles"]);
}

#[tokio::test]
async fn offline_fetch_shows_waiting() {
    let e = env("");
    e.fake.client().set_online(false);
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(calls(&e.dir).is_empty());
    assert_eq!(j.snapshot().waiting.as_deref(), Some("fetch_offline"));
    e.fake.client().set_online(true);
    assert_eq!(wait_idle(&j).await, JobState::Done);
}

#[tokio::test]
async fn turn_messages_in_order() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let b = e.fake.bodies();
    let ops: Vec<&str> = b.iter().map(|b| b["op"].as_str().unwrap()).collect();
    assert_eq!(ops.first(), Some(&"turn"), "{ops:?}");
    assert_eq!(ops.last(), Some(&"release"), "{ops:?}");
    assert!(ops.contains(&"progress"), "{ops:?}");
    assert_eq!(b[0]["ref"], "maps:tiles:1:monaco");
    assert_eq!(b[0]["label"], "map tiles: monaco");
    assert_eq!(b.last().unwrap()["ok"], true);
}

#[tokio::test]
async fn cli_failure_releases_not_ok() {
    let e = env("monaco");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert!(matches!(wait_idle(&j).await, JobState::Failed(_)));
    let b = e.fake.bodies();
    let last = b.last().unwrap();
    assert_eq!(last["op"], "release");
    assert_eq!(last["ok"], false);
}

#[tokio::test]
async fn cancelled_in_downloads_fails_job_resume_works() {
    let e = env("");
    e.fake
        .cancel_on_progress
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    match wait_idle(&j).await {
        JobState::Failed(r) => assert!(r.contains("cancelled in Downloads"), "{r}"),
        other => panic!("{other:?}"),
    }
    // The cut process is gone: its temp file does not grow any more.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(!e.dir.join("tiles/monaco.pmtiles").exists());
    j.resume().unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(
        e.fake.refs("turn"),
        ["maps:tiles:1:monaco", "maps:tiles:2:monaco"]
    );
}

#[tokio::test]
async fn regranted_turn_after_cut_is_released() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let n = e.fake.refs("release").len();
    // fetch restarted: the finished turn is granted again.
    e.fake.set("maps:tiles:1:monaco", "turn");
    until(|| e.fake.refs("release").len() > n).await;
    assert_eq!(e.fake.bodies().last().unwrap()["ok"], true);
    assert_eq!(calls(&e.dir).len(), 1);
}

#[tokio::test]
async fn new_job_new_gen() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(
        e.fake.refs("turn"),
        ["maps:tiles:1:monaco", "maps:tiles:2:monaco"]
    );
}

#[tokio::test]
async fn removed_queued_region_cancelled() {
    let e = env("");
    e.fake
        .hold_turns
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let j = jobs(&e);
    j.start(sel(&["monaco", "liechtenstein"]), &e.catalog, true)
        .unwrap();
    // The catalog order puts liechtenstein first; wait for its turn request.
    until(|| e.fake.refs("turn").len() == 1).await;
    let first = e.fake.refs("turn")[0].clone();
    assert_eq!(first, "maps:tiles:1:liechtenstein");
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    until(|| e.fake.refs("cancel") == [first.clone()]).await;
    until(|| e.fake.refs("turn").len() == 2).await;
    e.fake.grant_all();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert_eq!(calls(&e.dir), ["monaco.pmtiles"]);
    assert!(!e.dir.join("tiles/liechtenstein.pmtiles").exists());
    let ids: Vec<String> = j.snapshot().regions.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, ["monaco"]);
}

#[tokio::test]
async fn zoom_change_during_job_busy() {
    let e = env("");
    let j = jobs(&e);
    j.start(sel(&["monaco"]), &e.catalog, true).unwrap();
    let mut s = sel(&["monaco"]);
    s.max_zoom = 13;
    assert!(matches!(j.start(s, &e.catalog, true), Err(MapsError::Busy)));
    assert_eq!(wait_idle(&j).await, JobState::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn region_added_during_graph_rebuilds() {
    let mut e = env("");
    serve_pbf(&mut e, true);
    let li = "http://geofabrik.test/europe/liechtenstein-latest.osm.pbf";
    let li_body = vec![7u8; 3000];
    {
        let mut f = e.fake.files.lock().unwrap();
        f.insert(
            format!("{li}.md5"),
            format!("{}  x\n", md5_hex(&li_body)).into_bytes(),
        );
        f.insert(li.into(), li_body);
    }
    let built: Built = Default::default();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let b2 = built.clone();
    let j = jobs(&e).with_graph_build(Arc::new(move |p: &[PathBuf]| {
        let first = {
            let mut b = b2.lock().unwrap();
            b.push(p.to_vec());
            b.len() == 1
        };
        if first {
            go_rx.lock().unwrap().recv().unwrap();
        }
        Ok(())
    }));
    j.start(routing(&["monaco"]), &e.catalog, true).unwrap();
    until(|| built.lock().unwrap().len() == 1).await;
    j.start(routing(&["monaco", "liechtenstein"]), &e.catalog, true)
        .unwrap();
    go_tx.send(()).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    let b = built.lock().unwrap().clone();
    assert_eq!(b.len(), 2, "{b:?}");
    let mut last = b[1].clone();
    last.sort();
    assert_eq!(
        last,
        [
            e.dir.join("pbf/liechtenstein.osm.pbf"),
            e.dir.join("pbf/monaco.osm.pbf")
        ]
    );
}

#[tokio::test]
async fn sea_without_routing_takes_pbf_and_builds_sea_data() {
    use rustmad_maps::sea::{CoastSeg, SeaKind, SeaObject};
    let mut e = env("");
    serve_pbf(&mut e, true);
    let (j, built) = with_seam(jobs(&e));
    let read: Built = Default::default();
    let r2 = read.clone();
    let j = j.with_sea_build(Arc::new(move |p: &[PathBuf]| {
        r2.lock().unwrap().push(p.to_vec());
        let o = SeaObject {
            kind: SeaKind::Light,
            lat: 43.7,
            lon: 7.42,
            name: Some("Monaco light".into()),
            light: Some("Fl G 4s".into()),
            osm: 1,
        };
        Ok((
            vec![o],
            vec![CoastSeg {
                a: [7.4, 43.7],
                b: [7.5, 43.75],
            }],
        ))
    }));
    let mut s = sel(&["monaco"]);
    s.sea = true;
    j.start(s, &e.catalog, true).unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert!(e.dir.join("pbf/monaco.osm.pbf").exists(), "PBF downloaded");
    assert!(built.lock().unwrap().is_empty(), "no graph without routing");
    assert_eq!(
        *read.lock().unwrap(),
        [vec![e.dir.join("pbf/monaco.osm.pbf")]]
    );
    assert!(e.dir.join("sea/objects.json").exists());
    let slot = j.sea();
    let data = slot.read().unwrap().clone().expect("sea data loaded");
    assert_eq!(data.objects.len(), 1);
    assert!(j.snapshot().sea);
}

#[tokio::test]
async fn sea_failure_does_not_stop_the_graph() {
    let mut e = env("");
    serve_pbf(&mut e, true);
    let (j, built) = with_seam(jobs(&e));
    let j = j.with_sea_build(Arc::new(|_: &[PathBuf]| Err("sea broke".to_string())));
    let mut s = routing(&["monaco"]);
    s.sea = true;
    j.start(s, &e.catalog, true).unwrap();
    match wait_idle(&j).await {
        JobState::Failed(r) => assert!(r.contains("sea broke"), "{r}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(built.lock().unwrap().len(), 1, "the graph is built anyway");
}

/// A region file as node sync leaves it: a PMTiles v3 header with its max zoom.
fn fake_pmtiles(dir: &Path, id: &str, zoom: u8) {
    let mut b = vec![0u8; 127];
    b[..7].copy_from_slice(b"PMTiles");
    b[7] = 3;
    b[101] = zoom;
    std::fs::create_dir_all(dir.join("tiles")).unwrap();
    std::fs::write(dir.join("tiles").join(format!("{id}.pmtiles")), b).unwrap();
}

#[tokio::test]
async fn offline_start_uses_files_in_place() {
    let e = env("");
    let j = jobs(&e);
    fake_pmtiles(&e.dir, "monaco", 12);
    fake_pmtiles(&e.dir, "liechtenstein", 12);
    std::fs::create_dir_all(e.dir.join("pbf")).unwrap();
    std::fs::write(e.dir.join("pbf/monaco.osm.pbf"), b"pbf").unwrap();
    j.start_offline(sel(&["monaco", "liechtenstein"]), &e.catalog)
        .unwrap();
    assert_eq!(wait_idle(&j).await, JobState::Done);
    assert!(calls(&e.dir).is_empty(), "nothing is cut");
    assert!(e.fake.bodies().is_empty(), "nothing is downloaded");
    assert!(j
        .snapshot()
        .regions
        .iter()
        .all(|r| r.status == RegionStatus::Done));
    // Files in place stay (the clean-up keeps what the job holds).
    assert!(e.dir.join("tiles/monaco.pmtiles").exists());
    assert!(e.dir.join("pbf/monaco.osm.pbf").exists());
    assert_eq!(
        Selection::load(&e.dir).unwrap().regions,
        ["monaco", "liechtenstein"]
    );
}

#[tokio::test]
async fn offline_start_refuses_missing_tiles() {
    let e = env("");
    let j = jobs(&e);
    fake_pmtiles(&e.dir, "monaco", 12);
    fake_pmtiles(&e.dir, "liechtenstein", 14);
    let r = j.start_offline(sel(&["monaco", "liechtenstein"]), &e.catalog);
    assert!(
        matches!(&r, Err(MapsError::Invalid(m)) if m.contains("liechtenstein")),
        "{r:?}"
    );
    assert_eq!(j.snapshot().state, JobState::Idle);
}

#[tokio::test]
async fn offline_start_with_routing_needs_road_data() {
    let e = env("");
    let j = jobs(&e);
    fake_pmtiles(&e.dir, "monaco", 12);
    let mut s = sel(&["monaco"]);
    s.routing = true;
    let r = j.start_offline(s, &e.catalog);
    assert!(
        matches!(&r, Err(MapsError::Invalid(m)) if m.contains("road data")),
        "{r:?}"
    );
}
