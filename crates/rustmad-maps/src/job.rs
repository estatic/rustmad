//! Download job: one `versatiles convert` per region, in its own process group.
//!
//! State is kept in `<dir>/state.json`. A service restart during a job leaves the state
//! `interrupted`; "resume" cuts only the regions that are not done. Progress goes out as
//! events (`progress`, `done`, `failed`) and in [`Jobs::snapshot`].

use crate::catalog::{expand, file_stem, Region};
use crate::config::Config;
use crate::error::MapsError;
use crate::estimate::{check_space, estimate, free_bytes};
use crate::progress::{progress, Progress};
use crate::selection::Selection;
use crate::tiles::TileStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Receiver of job events (MQTT presence in the service, a list in tests).
pub trait EventSink: Send + Sync {
    fn publish(&self, name: &str, data: Value);
}

/// No broker: events are dropped.
pub struct NoEvents;

impl EventSink for NoEvents {
    fn publish(&self, _: &str, _: Value) {}
}

/// Job events → MQTT `rustmad/maps/events/<name>` (QoS 0, never blocks the job).
pub struct PresenceSink(pub Arc<rustmad_component::presence::Presence>);

impl EventSink for PresenceSink {
    fn publish(&self, name: &str, data: Value) {
        let p = self.0.clone();
        let name = name.to_string();
        tokio::spawn(async move {
            if let Err(e) = p.publish_event(&name, data).await {
                eprintln!("rustmad-maps: event {name}: {e}");
            }
        });
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "state", content = "reason")]
pub enum JobState {
    #[default]
    Idle,
    Running,
    Interrupted,
    Done,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RegionStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionState {
    pub id: String,
    pub status: RegionStatus,
    pub bytes: u64,
    pub expected: u64,
    pub bbox: [f64; 4],
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(flatten)]
    pub state: JobState,
    pub max_zoom: u8,
    pub regions: Vec<RegionState>,
    pub progress: Progress,
}

pub struct Jobs {
    dir: PathBuf,
    versatiles: PathBuf,
    planet_url: String,
    ratio: BTreeMap<u8, f64>,
    tick: Duration,
    tiles: Arc<TileStore>,
    sink: Arc<dyn EventSink>,
    snap: Mutex<Snapshot>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Jobs {
    pub fn new(cfg: &Config, tiles: Arc<TileStore>, sink: Arc<dyn EventSink>) -> Arc<Jobs> {
        Arc::new(Jobs {
            dir: cfg.dir.clone(),
            versatiles: cfg.versatiles.clone(),
            planet_url: cfg.planet_url.clone(),
            ratio: cfg.ratio.clone(),
            tick: Duration::from_secs(2),
            tiles,
            sink,
            snap: Mutex::new(Snapshot::default()),
            task: Mutex::new(None),
        })
    }

    /// Progress poll interval (default 2 s).
    pub fn with_tick(self: Arc<Self>, tick: Duration) -> Arc<Self> {
        let mut j = Arc::try_unwrap(self).unwrap_or_else(|_| panic!("with_tick before use"));
        j.tick = tick;
        Arc::new(j)
    }

    fn tiles_dir(&self) -> PathBuf {
        self.dir.join("tiles")
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snap.lock().unwrap().clone()
    }

    /// On service start: load `state.json`; a running job becomes `interrupted`;
    /// leftover temp files of the CLI are removed.
    pub fn recover(&self) {
        if let Ok(rd) = std::fs::read_dir(self.tiles_dir()) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with('.') && n.ends_with(".pmtiles.tmp") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let Ok(raw) = std::fs::read(self.dir.join("state.json")) else {
            return;
        };
        let Ok(mut s) = serde_json::from_slice::<Snapshot>(&raw) else {
            eprintln!("rustmad-maps: state.json unreadable, starting idle");
            return;
        };
        if s.state == JobState::Running {
            s.state = JobState::Interrupted;
            for r in &mut s.regions {
                if r.status == RegionStatus::Running {
                    r.status = RegionStatus::Pending;
                    r.bytes = 0;
                }
            }
        }
        *self.snap.lock().unwrap() = s;
        self.save();
    }

    fn save(&self) {
        let s = self.snapshot();
        let _ = std::fs::create_dir_all(&self.dir);
        let tmp = self.dir.join("state.json.tmp");
        if let Ok(body) = serde_json::to_vec_pretty(&s) {
            if std::fs::write(&tmp, body).is_ok() {
                let _ = std::fs::rename(&tmp, self.dir.join("state.json"));
            }
        }
    }

    fn is_running(&self) -> bool {
        self.snapshot().state == JobState::Running
    }

    /// Start a download of the selection (after the user's confirmation).
    pub fn start(
        self: &Arc<Self>,
        sel: Selection,
        catalog: &[Region],
        confirm: bool,
    ) -> Result<(), MapsError> {
        if !confirm {
            return Err(MapsError::Invalid("confirm the download first".into()));
        }
        if self.is_running() {
            return Err(MapsError::Busy);
        }
        sel.validate(catalog)?;
        let leaves = expand(catalog, &sel.regions);
        if leaves.is_empty() {
            return Err(MapsError::Invalid("no regions selected".into()));
        }
        let mut regions = Vec::new();
        for id in &leaves {
            let r = catalog.iter().find(|r| &r.id == id).expect("expanded id");
            let file = self.tiles_dir().join(format!("{}.pmtiles", file_stem(id)));
            let have = pmtiles_max_zoom(&file) == Some(sel.max_zoom);
            regions.push(RegionState {
                id: id.clone(),
                status: if have {
                    RegionStatus::Done
                } else {
                    RegionStatus::Pending
                },
                bytes: if have { file_len(&file) } else { 0 },
                expected: estimate(&[r], sel.max_zoom, &self.ratio),
                bbox: r.bbox,
            });
        }
        let need: u64 = regions
            .iter()
            .filter(|r| r.status != RegionStatus::Done)
            .map(|r| r.expected)
            .sum();
        std::fs::create_dir_all(self.tiles_dir())?;
        check_space(need, free_bytes(&self.dir)?)?;
        sel.save(&self.dir)?;
        {
            let mut s = self.snap.lock().unwrap();
            if s.state == JobState::Running {
                return Err(MapsError::Busy);
            }
            *s = Snapshot {
                state: JobState::Running,
                max_zoom: sel.max_zoom,
                regions,
                progress: Progress::default(),
            };
        }
        self.save();
        self.spawn();
        Ok(())
    }

    /// Continue an interrupted or failed job: cut only the regions that are not done.
    pub fn resume(self: &Arc<Self>) -> Result<(), MapsError> {
        {
            let mut s = self.snap.lock().unwrap();
            match s.state {
                JobState::Running => return Err(MapsError::Busy),
                JobState::Interrupted | JobState::Failed(_) => {}
                _ => return Err(MapsError::Invalid("no interrupted download".into())),
            }
            for r in &mut s.regions {
                if r.status != RegionStatus::Done {
                    r.status = RegionStatus::Pending;
                    r.bytes = 0;
                }
            }
            s.state = JobState::Running;
        }
        self.save();
        self.spawn();
        Ok(())
    }

    fn spawn(self: &Arc<Self>) {
        let me = self.clone();
        let h = tokio::spawn(async move { me.run().await });
        *self.task.lock().unwrap() = Some(h);
    }

    /// Test hook: stop the job task as a crash would (state stays `running`).
    #[doc(hidden)]
    pub fn abort_for_test(&self) {
        if let Some(h) = self.task.lock().unwrap().take() {
            h.abort();
        }
    }

    async fn run(self: Arc<Self>) {
        let started = Instant::now();
        let max_zoom = self.snapshot().max_zoom;
        loop {
            let next = {
                let mut s = self.snap.lock().unwrap();
                let i = s
                    .regions
                    .iter()
                    .position(|r| r.status == RegionStatus::Pending);
                if let Some(i) = i {
                    s.regions[i].status = RegionStatus::Running;
                }
                i.map(|i| s.regions[i].clone())
            };
            self.save();
            let Some(region) = next else { break };
            if let Err(reason) = self.cut(&region, max_zoom, started).await {
                {
                    let mut s = self.snap.lock().unwrap();
                    if let Some(r) = s.regions.iter_mut().find(|r| r.id == region.id) {
                        r.status = RegionStatus::Failed;
                    }
                    s.state = JobState::Failed(reason.clone());
                }
                self.save();
                self.sink
                    .publish("failed", json!({ "region": region.id, "reason": reason }));
                return;
            }
        }
        self.remove_deselected();
        self.tiles.reload(&self.dir).await;
        {
            let mut s = self.snap.lock().unwrap();
            s.state = JobState::Done;
            let total: u64 = s.regions.iter().map(|r| r.bytes).sum();
            let n = s.regions.len();
            s.progress = progress(started.elapsed(), n, n, total, total);
        }
        self.save();
        let p = self.snapshot().progress;
        self.sink.publish("done", json!(p));
    }

    /// One region: run the CLI, poll the size of its temp file for progress.
    async fn cut(&self, r: &RegionState, max_zoom: u8, started: Instant) -> Result<(), String> {
        let stem = file_stem(&r.id);
        let out = self.tiles_dir().join(format!("{stem}.pmtiles"));
        let tmp = self.tiles_dir().join(format!(".{stem}.pmtiles.tmp"));
        let bbox = format!("{},{},{},{}", r.bbox[0], r.bbox[1], r.bbox[2], r.bbox[3]);
        let zoom = max_zoom.to_string();
        let args: [&OsStr; 9] = [
            OsStr::new("convert"),
            OsStr::new("-c"),
            OsStr::new("gzip"),
            OsStr::new("--bbox"),
            OsStr::new(&bbox),
            OsStr::new("--max-zoom"),
            OsStr::new(&zoom),
            OsStr::new(&self.planet_url),
            out.as_os_str(),
        ];
        let child =
            rustmad_proc::spawn_group(&self.versatiles, &args).map_err(|e| e.to_string())?;
        let wait = child.wait();
        tokio::pin!(wait);
        let mut tick = tokio::time::interval(self.tick);
        let result = loop {
            tokio::select! {
                res = &mut wait => break res,
                _ = tick.tick() => self.report(&r.id, file_len(&tmp), started),
            }
        };
        result.map_err(|e| e.to_string())?;
        let bytes = file_len(&out);
        {
            let mut s = self.snap.lock().unwrap();
            if let Some(x) = s.regions.iter_mut().find(|x| x.id == r.id) {
                x.status = RegionStatus::Done;
                x.bytes = bytes;
            }
        }
        self.report(&r.id, 0, started);
        Ok(())
    }

    /// Update the progress (current region has `current` bytes) and publish it.
    fn report(&self, region: &str, current: u64, started: Instant) {
        let p = {
            let mut s = self.snap.lock().unwrap();
            let done_n = s
                .regions
                .iter()
                .filter(|r| r.status == RegionStatus::Done)
                .count();
            let total: u64 = s.regions.iter().map(|r| r.expected.max(r.bytes)).sum();
            let done: u64 = s
                .regions
                .iter()
                .map(|r| match r.status {
                    RegionStatus::Done => r.expected.max(r.bytes),
                    RegionStatus::Running => current.min(r.expected),
                    _ => 0,
                })
                .sum();
            s.progress = progress(started.elapsed(), done_n, s.regions.len(), done, total);
            s.progress.clone()
        };
        self.save();
        let mut data = json!(p);
        data["region"] = region.into();
        self.sink.publish("progress", data);
    }

    /// After success: delete region files that are not in the current job.
    fn remove_deselected(&self) {
        let keep: BTreeSet<String> = self
            .snapshot()
            .regions
            .iter()
            .map(|r| format!("{}.pmtiles", file_stem(&r.id)))
            .collect();
        if let Ok(rd) = std::fs::read_dir(self.tiles_dir()) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.ends_with(".pmtiles") && !n.starts_with('.') && !keep.contains(&n) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// Max zoom from a PMTiles v3 header (byte 101); none if the file is not PMTiles.
fn pmtiles_max_zoom(p: &Path) -> Option<u8> {
    use std::io::Read;
    let mut b = [0u8; 127];
    std::fs::File::open(p).ok()?.read_exact(&mut b).ok()?;
    (&b[..7] == b"PMTiles" && b[7] == 3).then_some(b[101])
}
