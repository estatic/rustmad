//! Download job: one `versatiles convert` per region, in its own process group.
//!
//! State is kept in `<dir>/state.json`. A service restart during a job leaves the state
//! `interrupted`; "resume" cuts only the regions that are not done. Progress goes out as
//! events (`progress`, `done`, `failed`) and in [`Jobs::snapshot`].

use crate::catalog::{expand, file_stem, Region};
use crate::config::Config;
use crate::error::MapsError;
use crate::estimate::{check_space, estimate, free_bytes};
use crate::fetch::{FetchClient, Until, Waiting};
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
    #[serde(default)]
    pub pbf_url: String,
    #[serde(default)]
    pub pbf_done: bool,
    /// Taken out of the selection during the job: not cut, dropped at the end.
    #[serde(default)]
    pub removed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(flatten)]
    pub state: JobState,
    pub max_zoom: u8,
    pub regions: Vec<RegionState>,
    pub progress: Progress,
    #[serde(default)]
    pub routing: bool,
    #[serde(default)]
    pub sea: bool,
    /// `tiles`, `pbf`, `sea`, `graph` while running.
    #[serde(default)]
    pub phase: String,
    /// Job generation: part of every download queue ref; up on every start and resume,
    /// so old retained task states never match a new request.
    #[serde(default)]
    pub gen: u64,
    /// `fetch_offline` or `queue` while the job waits for the download service.
    #[serde(default)]
    pub waiting: Option<String>,
}

/// The current router, swapped after a graph build.
pub type SharedRouter = Arc<std::sync::RwLock<Option<Arc<crate::route::Router>>>>;

/// The current sea data, swapped after the sea phase.
pub type SharedSea = Arc<std::sync::RwLock<Option<Arc<crate::sea::SeaData>>>>;

/// Test seam for the sea phase: PBF paths → objects and coastline.
pub type SeaBuild = Arc<
    dyn Fn(&[PathBuf]) -> Result<(Vec<crate::sea::SeaObject>, Vec<crate::sea::CoastSeg>), String>
        + Send
        + Sync,
>;

/// Test seam for the graph phase: gets the PBF paths.
pub type GraphBuild = Arc<dyn Fn(&[PathBuf]) -> Result<(), String> + Send + Sync>;

async fn md5_async(p: PathBuf) -> Result<String, String> {
    tokio::task::spawn_blocking(move || crate::pbf::md5_file(&p))
        .await
        .map_err(|e| e.to_string())?
}

pub struct Jobs {
    dir: PathBuf,
    versatiles: PathBuf,
    planet_url: String,
    geofabrik_url: String,
    ratio: BTreeMap<u8, f64>,
    tick: Duration,
    router: SharedRouter,
    tiles: Arc<TileStore>,
    sink: Arc<dyn EventSink>,
    fetch: Arc<FetchClient>,
    /// Tile turns this process finished: a repeated grant is released at once.
    finished: Arc<Mutex<BTreeSet<String>>>,
    watcher: std::sync::Once,
    graph_build: Option<GraphBuild>,
    sea: SharedSea,
    sea_build: Option<SeaBuild>,
    /// Memory limit of the graph build child (`buildproc::limit_bytes`).
    graph_mem: Option<u64>,
    snap: Mutex<Snapshot>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Jobs {
    pub fn new(
        cfg: &Config,
        tiles: Arc<TileStore>,
        sink: Arc<dyn EventSink>,
        fetch: Arc<FetchClient>,
    ) -> Arc<Jobs> {
        Arc::new(Jobs {
            dir: cfg.dir.clone(),
            versatiles: cfg.versatiles.clone(),
            planet_url: cfg.planet_url.clone(),
            geofabrik_url: cfg.geofabrik_url.clone(),
            ratio: cfg.ratio.clone(),
            router: Default::default(),
            tick: Duration::from_secs(2),
            tiles,
            sink,
            fetch,
            finished: Default::default(),
            watcher: std::sync::Once::new(),
            graph_build: None,
            sea: Default::default(),
            sea_build: None,
            graph_mem: crate::buildproc::limit_bytes(cfg.graph_memory_gb),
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

    /// Test seam: the graph phase calls `f(paths)` in place of the real build.
    #[doc(hidden)]
    pub fn with_graph_build(self: Arc<Self>, f: GraphBuild) -> Arc<Self> {
        let mut j = Arc::try_unwrap(self).unwrap_or_else(|_| panic!("with_graph_build before use"));
        j.graph_build = Some(f);
        Arc::new(j)
    }

    /// Test seam: the sea phase calls `f(paths)` in place of reading the PBFs.
    #[doc(hidden)]
    pub fn with_sea_build(self: Arc<Self>, f: SeaBuild) -> Arc<Self> {
        let mut j = Arc::try_unwrap(self).unwrap_or_else(|_| panic!("with_sea_build before use"));
        j.sea_build = Some(f);
        Arc::new(j)
    }

    /// The sea data slot (shared with the HTTP and MCP handlers).
    pub fn sea(&self) -> SharedSea {
        self.sea.clone()
    }

    /// The router slot (shared with the HTTP and MCP handlers).
    pub fn router(&self) -> SharedRouter {
        self.router.clone()
    }

    fn pbf_path(&self, id: &str) -> PathBuf {
        self.dir
            .join("pbf")
            .join(format!("{}.osm.pbf", file_stem(id)))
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
        sel.validate(catalog)?;
        let leaves = expand(catalog, &sel.regions);
        if leaves.is_empty() {
            return Err(MapsError::Invalid("no regions selected".into()));
        }
        if self.is_running() {
            return self.merge(sel, &leaves, catalog);
        }
        let regions: Vec<RegionState> = leaves
            .iter()
            .map(|id| self.region_state(id, catalog, sel.max_zoom))
            .collect();
        self.launch(&sel, regions)
    }

    /// Node sync: start a job over region files another node copied in place. Nothing
    /// is cut or downloaded: every region needs its tiles at the selection's zoom, and
    /// its road data when routing or sea is on. The graph and sea data are built here.
    pub fn start_offline(
        self: &Arc<Self>,
        sel: Selection,
        catalog: &[Region],
    ) -> Result<(), MapsError> {
        sel.validate(catalog)?;
        let leaves = expand(catalog, &sel.regions);
        if leaves.is_empty() {
            return Err(MapsError::Invalid("no regions selected".into()));
        }
        if self.is_running() {
            return Err(MapsError::Busy);
        }
        let mut regions = Vec::new();
        for id in &leaves {
            let mut r = self.region_state(id, catalog, sel.max_zoom);
            if r.status != RegionStatus::Done {
                return Err(MapsError::Invalid(format!(
                    "no map tiles for {id} at zoom {}",
                    sel.max_zoom
                )));
            }
            r.pbf_done = self.pbf_path(id).is_file();
            if (sel.routing || sel.sea) && !r.pbf_done {
                return Err(MapsError::Invalid(format!("no road data for {id}")));
            }
            regions.push(r);
        }
        self.launch(&sel, regions)
    }

    /// Save the selection and run the job over `regions`.
    fn launch(
        self: &Arc<Self>,
        sel: &Selection,
        regions: Vec<RegionState>,
    ) -> Result<(), MapsError> {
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
            let gen = s.gen + 1;
            *s = Snapshot {
                gen,
                waiting: None,
                state: JobState::Running,
                max_zoom: sel.max_zoom,
                regions,
                progress: Progress::default(),
                routing: sel.routing,
                sea: sel.sea,
                phase: "tiles".into(),
            };
        }
        self.save();
        self.spawn();
        Ok(())
    }

    fn region_state(&self, id: &str, catalog: &[Region], max_zoom: u8) -> RegionState {
        let r = catalog.iter().find(|r| r.id == id).expect("expanded id");
        let file = self.tiles_dir().join(format!("{}.pmtiles", file_stem(id)));
        let have = pmtiles_max_zoom(&file) == Some(max_zoom);
        RegionState {
            id: id.to_string(),
            status: if have {
                RegionStatus::Done
            } else {
                RegionStatus::Pending
            },
            bytes: if have { file_len(&file) } else { 0 },
            expected: estimate(&[r], max_zoom, &self.ratio),
            bbox: r.bbox,
            pbf_url: r
                .pbf_url
                .replacen("https://download.geofabrik.de/", &self.geofabrik_url, 1),
            pbf_done: false,
            removed: false,
        }
    }

    /// A new selection while the job runs: new regions join the job, regions taken out
    /// are marked `removed` (a cut still waiting in the queue is cancelled). Another
    /// zoom → `Busy`.
    fn merge(
        &self,
        sel: Selection,
        leaves: &[String],
        catalog: &[Region],
    ) -> Result<(), MapsError> {
        let mut cancel = Vec::new();
        {
            let mut s = self.snap.lock().unwrap();
            // The job ended or is closing since the caller looked: a short window, the
            // user presses Download again.
            if s.state != JobState::Running || s.phase == "finishing" || s.max_zoom != sel.max_zoom
            {
                return Err(MapsError::Busy);
            }
            let mut added = Vec::new();
            for id in leaves {
                match s.regions.iter_mut().find(|r| &r.id == id) {
                    Some(r) => r.removed = false,
                    None => added.push(self.region_state(id, catalog, sel.max_zoom)),
                }
            }
            let need: u64 = added
                .iter()
                .filter(|r| r.status != RegionStatus::Done)
                .map(|r| r.expected)
                .sum();
            check_space(need, free_bytes(&self.dir)?)?;
            let gen = s.gen;
            for r in s.regions.iter_mut() {
                if !leaves.contains(&r.id) && !r.removed {
                    r.removed = true;
                    let tref = format!("maps:tiles:{gen}:{}", file_stem(&r.id));
                    if r.status == RegionStatus::Running
                        && self.fetch.state(&tref).as_deref() == Some("queued")
                    {
                        cancel.push(tref);
                    }
                }
            }
            s.regions.extend(added);
            s.routing = sel.routing;
            s.sea = sel.sea;
        }
        sel.save(&self.dir)?;
        self.save();
        for r in cancel {
            let _ = self.fetch.send(json!({"op": "cancel", "ref": r}));
        }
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
            s.gen += 1;
            s.waiting = None;
        }
        self.save();
        self.spawn();
        Ok(())
    }

    fn spawn(self: &Arc<Self>) {
        self.watcher.call_once(|| self.watch_regrants());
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

    /// Tiles, then road data and the graph; again while the selection grows.
    async fn run(self: Arc<Self>) {
        let started = Instant::now();
        let max_zoom = self.snapshot().max_zoom;
        loop {
            loop {
                let next = {
                    let mut s = self.snap.lock().unwrap();
                    let i = s
                        .regions
                        .iter()
                        .position(|r| r.status == RegionStatus::Pending && !r.removed);
                    if let Some(i) = i {
                        s.regions[i].status = RegionStatus::Running;
                        s.phase = "tiles".into();
                    }
                    i.map(|i| s.regions[i].clone())
                };
                self.save();
                let Some(region) = next else { break };
                if let Err(reason) = self.cut(&region, max_zoom, started).await {
                    if self.is_removed(&region.id) {
                        continue;
                    }
                    self.fail(&region.id, reason);
                    return;
                }
            }
            let snap = self.snapshot();
            if snap.routing || snap.sea {
                if let Err((region, reason)) = self.routing_phases().await {
                    self.fail(&region, reason);
                    return;
                }
            }
            // Check and close under one lock: a region added in between is not lost.
            let more = {
                let mut s = self.snap.lock().unwrap();
                let more = has_work(&s);
                if !more {
                    s.phase = "finishing".into();
                    s.regions.retain(|r| !r.removed);
                }
                more
            };
            if !more {
                break;
            }
        }
        self.remove_deselected();
        self.tiles.reload(&self.dir).await;
        {
            let mut s = self.snap.lock().unwrap();
            s.state = JobState::Done;
            s.phase.clear();
            let total: u64 = s.regions.iter().map(|r| r.bytes).sum();
            let n = s.regions.len();
            s.progress = progress(started.elapsed(), n, n, total, total);
        }
        self.save();
        let p = self.snapshot().progress;
        self.sink.publish("done", json!(p));
    }

    fn is_removed(&self, id: &str) -> bool {
        self.snapshot()
            .regions
            .iter()
            .any(|r| r.id == id && r.removed)
    }

    fn fail(&self, region: &str, reason: String) {
        {
            let mut s = self.snap.lock().unwrap();
            if let Some(r) = s.regions.iter_mut().find(|r| r.id == region) {
                r.status = RegionStatus::Failed;
            }
            s.state = JobState::Failed(reason.clone());
        }
        self.save();
        self.sink
            .publish("failed", json!({ "region": region, "reason": reason }));
    }

    /// fetch restarted during or after a cut and grants a finished turn again: give it back.
    fn watch_regrants(&self) {
        let fetch = self.fetch.clone();
        let finished = self.finished.clone();
        let mut rx = fetch.changes();
        tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let refs: Vec<String> = finished.lock().unwrap().iter().cloned().collect();
                for r in refs {
                    if fetch.state(&r).as_deref() == Some("turn") {
                        let _ = fetch.send(json!({"op": "release", "ref": r, "ok": true}));
                    }
                }
            }
        });
    }

    fn set_waiting(&self, w: Option<Waiting>) {
        let w = w.map(|w| match w {
            Waiting::Offline => "fetch_offline".to_string(),
            Waiting::Queue => "queue".to_string(),
        });
        let changed = {
            let mut s = self.snap.lock().unwrap();
            let c = s.waiting != w;
            s.waiting = w;
            c
        };
        if changed {
            self.save();
        }
    }

    fn set_phase(&self, phase: &str) {
        self.snap.lock().unwrap().phase = phase.into();
        self.save();
    }

    /// Progress of a routing phase: `done`/`total` in phase units (bytes, per mille).
    fn report_phase(&self, region: &str, done: u64, total: u64, started: Instant) {
        let p = {
            let mut s = self.snap.lock().unwrap();
            let n = s.regions.len();
            let k = s.regions.iter().filter(|r| r.pbf_done).count();
            s.progress = progress(started.elapsed(), k, n, done, total);
            s.progress.clone()
        };
        self.save();
        let mut data = json!(p);
        data["region"] = region.into();
        data["phase"] = self.snapshot().phase.into();
        self.sink.publish("progress", data);
    }

    /// One region's PBF through the download queue: its `.md5` first (a good file in
    /// place is kept), then the PBF, then the md5 check.
    async fn fetch_pbf(&self, r: &RegionState, gen: u64) -> Result<(), String> {
        let stem = file_stem(&r.id);
        let pbf = self.pbf_path(&r.id);
        let md5p = self.dir.join("pbf").join(format!("{stem}.osm.pbf.md5"));
        self.fetch
            .request(
                json!({"op": "download", "ref": format!("maps:md5:{gen}:{stem}"),
                       "url": format!("{}.md5", r.pbf_url),
                       "dest": format!("pbf/{stem}.osm.pbf.md5"),
                       "label": format!("road data: {} (md5)", r.id)}),
                Until::Done,
                &|w| self.set_waiting(w),
            )
            .await?;
        let text = std::fs::read_to_string(&md5p);
        let _ = std::fs::remove_file(&md5p);
        let text = text.map_err(|e| format!("{}: {e}", md5p.display()))?;
        let want = crate::pbf::parse_md5(&text).map_err(|e| format!("{}.md5: {e}", r.pbf_url))?;
        if pbf.exists() && md5_async(pbf.clone()).await? == want {
            return Ok(());
        }
        let pref = format!("maps:pbf:{gen}:{stem}");
        let started = Instant::now();
        self.fetch
            .request(
                json!({"op": "download", "ref": pref, "url": r.pbf_url,
                       "dest": format!("pbf/{stem}.osm.pbf"),
                       "label": format!("road data: {}", r.id)}),
                Until::Done,
                &|w| {
                    self.set_waiting(w);
                    if let Some((d, t)) = self.fetch.progress(&pref) {
                        self.report_phase(&r.id, d, t.unwrap_or(d), started);
                    }
                },
            )
            .await?;
        let got = md5_async(pbf.clone()).await?;
        if got != want {
            let _ = std::fs::remove_file(&pbf);
            return Err(format!(
                "{}: md5 mismatch (got {got}, want {want})",
                r.pbf_url
            ));
        }
        Ok(())
    }

    /// PBF downloads, then the sea data (when `sea`), then the graph build and the router
    /// swap (when `routing`). Error: (region, reason).
    async fn routing_phases(self: &Arc<Self>) -> Result<(), (String, String)> {
        self.set_phase("pbf");
        let gen = self.snapshot().gen;
        while let Some(r) = self
            .snapshot()
            .regions
            .into_iter()
            .find(|r| !r.pbf_done && !r.removed)
        {
            let r = &r;
            self.fetch_pbf(r, gen)
                .await
                .map_err(|e| (r.id.clone(), e))?;
            if let Some(x) = self
                .snap
                .lock()
                .unwrap()
                .regions
                .iter_mut()
                .find(|x| x.id == r.id)
            {
                x.pbf_done = true;
            }
            self.save();
        }
        let paths: Vec<PathBuf> = self
            .snapshot()
            .regions
            .iter()
            .filter(|r| !r.removed)
            .map(|r| self.pbf_path(&r.id))
            .collect();
        // A sea failure does not cost the user the router: the graph is built anyway and
        // the job reports the sea failure after it.
        let sea = if self.snapshot().sea {
            self.sea_phase(&paths)
                .await
                .map_err(|e| ("sea".to_string(), e))
        } else {
            Ok(())
        };
        if self.snapshot().routing {
            self.graph_phase(&paths).await?;
        }
        sea
    }

    /// Run `rustmad-maps <sub> --mem-limit … --out <dir> <pbf>...` and report its progress
    /// lines in the current phase. Over the memory limit only the child dies; a stopped
    /// job drops the child (kill_on_drop).
    async fn build_child(
        &self,
        sub: &str,
        paths: &[PathBuf],
    ) -> Result<(), crate::buildproc::BuildError> {
        use crate::buildproc::BuildError;
        let exe = std::env::current_exe().map_err(|e| BuildError::Failed(e.to_string()))?;
        let mut cmd = tokio::process::Command::new(exe);
        cmd.arg(sub);
        if let Some(l) = self.graph_mem {
            cmd.arg("--mem-limit").arg(l.to_string());
        }
        cmd.arg("--out")
            .arg(&self.dir)
            .args(paths)
            // RLIMIT_AS counts address space, not resident memory. glibc: one 64 MB arena
            // per thread; FreeBSD jemalloc: freed space is retained. Both off for the child
            // (Slovakia: 1000 → 700 MB address space for a 520 MB resident peak).
            .env("MALLOC_ARENA_MAX", "2")
            .env("MALLOC_CONF", "retain:false")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| BuildError::Failed(format!("{sub}: {e}")))?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let err_text = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut s = String::new();
            let _ = tokio::io::BufReader::new(stderr)
                .read_to_string(&mut s)
                .await;
            s
        });
        let started = Instant::now();
        let phase = self.snapshot().phase;
        {
            use tokio::io::AsyncBufReadExt;
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if let Some(f) = l
                    .strip_prefix("progress ")
                    .and_then(|v| v.parse::<f32>().ok())
                {
                    self.report_phase(&phase, (f * 1000.0) as u64, 1000, started);
                }
            }
        }
        let status = child
            .wait()
            .await
            .map_err(|e| BuildError::Failed(e.to_string()))?;
        let err_text = err_text.await.unwrap_or_default();
        crate::buildproc::classify(status, &err_text)
    }

    /// The graph build in a child and the router swap.
    async fn graph_phase(self: &Arc<Self>, paths: &[PathBuf]) -> Result<(), (String, String)> {
        self.set_phase("graph");
        let pbf_bytes: u64 = paths
            .iter()
            .map(|p| std::fs::metadata(p).map_or(0, |m| m.len()))
            .sum();
        let need = crate::buildproc::estimate(pbf_bytes);
        let memory = |limit: Option<u64>| match limit {
            Some(l) => crate::buildproc::memory_reason(l, need),
            None => format!(
                "not enough memory for the routing graph (estimated need ~{:.1} GB)",
                need as f64 / (1u64 << 30) as f64
            ),
        };
        if self.graph_mem.is_some_and(|l| need > l) {
            return Err(("graph".to_string(), memory(self.graph_mem)));
        }
        if let Some(f) = self.graph_build.clone() {
            let p = paths.to_vec();
            return tokio::task::spawn_blocking(move || f(&p))
                .await
                .map_err(|e| ("graph".to_string(), e.to_string()))?
                .map_err(|e| ("graph".to_string(), e));
        }
        let fail = |e: String| ("graph".to_string(), e);
        match self.build_child("build-graph", paths).await {
            Ok(()) => {}
            Err(crate::buildproc::BuildError::Memory) => return Err(fail(memory(self.graph_mem))),
            Err(crate::buildproc::BuildError::Failed(m)) => return Err(fail(m)),
        }
        if let Some(reason) = crate::buildproc::serve_check(&self.dir, self.graph_mem) {
            return Err(fail(reason));
        }
        let dir = self.dir.clone();
        let built = tokio::task::spawn_blocking(move || {
            let (g, order) = crate::graph::load(&dir).map_err(|e| e.to_string())?;
            let (router, _) = crate::route::Router::new(g, Some(order));
            router.set_blockages(&crate::blockages::load(&dir));
            Ok::<_, String>(router)
        })
        .await
        .map_err(|e| fail(e.to_string()))?
        .map_err(fail)?;
        *self.router.write().unwrap() = Some(Arc::new(built));
        Ok(())
    }

    /// Sea objects and the coastline from the PBFs, in a child with the build memory
    /// limit: saved under `<dir>/sea`, then loaded into the sea slot.
    async fn sea_phase(self: &Arc<Self>, paths: &[PathBuf]) -> Result<(), String> {
        self.set_phase("sea");
        if let Some(f) = self.sea_build.clone() {
            let (dir, p) = (self.dir.clone(), paths.to_vec());
            tokio::task::spawn_blocking(move || {
                let (objects, coast) = f(&p)?;
                crate::sea::store::save(&dir, &objects, &coast).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
        } else {
            match self.build_child("build-sea", paths).await {
                Ok(()) => {}
                Err(crate::buildproc::BuildError::Memory) => {
                    return Err(match self.graph_mem {
                        Some(l) => format!(
                            "not enough memory for the sea data (limit {:.1} GB)",
                            l as f64 / (1u64 << 30) as f64
                        ),
                        None => "not enough memory for the sea data".to_string(),
                    })
                }
                Err(crate::buildproc::BuildError::Failed(m)) => return Err(m),
            }
        }
        let dir = self.dir.clone();
        let data = tokio::task::spawn_blocking(move || crate::sea::store::load(&dir))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("load the sea data: {e}"))?;
        *self.sea.write().unwrap() = Some(Arc::new(data));
        Ok(())
    }

    /// One region: take a turn on the download queue, run the CLI, poll the size of its
    /// temp file for progress, give the turn back.
    async fn cut(&self, r: &RegionState, max_zoom: u8, started: Instant) -> Result<(), String> {
        let stem = file_stem(&r.id);
        let tref = format!("maps:tiles:{}:{stem}", self.snapshot().gen);
        self.fetch
            .request(
                json!({"op": "turn", "ref": tref, "label": format!("map tiles: {}", r.id),
                       "bytes": r.expected}),
                Until::Turn,
                &|w| self.set_waiting(w),
            )
            .await?;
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
        let mut changes = self.fetch.changes();
        let result = loop {
            tokio::select! {
                res = &mut wait => break res.map_err(|e| e.to_string()),
                _ = tick.tick() => {
                    let done = file_len(&tmp);
                    self.report(&r.id, done, started);
                    let _ = self.fetch.send(json!({"op": "progress", "ref": tref,
                        "done": done, "total": r.expected}));
                }
                _ = changes.changed() => match self.fetch.state(&tref).as_deref() {
                    // Dropping the wait future kills the CLI's process group.
                    Some("cancelled") => break Err("cancelled in Downloads".to_string()),
                    Some("failed") => break Err("the download service ended the turn".to_string()),
                    _ => {}
                },
            }
        };
        let ok = result.is_ok();
        if ok {
            self.finished.lock().unwrap().insert(tref.clone());
        }
        let _ = self
            .fetch
            .send(json!({"op": "release", "ref": tref, "ok": ok}));
        result?;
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
        let keep_pbf: BTreeSet<PathBuf> = self
            .snapshot()
            .regions
            .iter()
            .filter(|r| r.pbf_done)
            .map(|r| self.pbf_path(&r.id))
            .collect();
        if let Ok(rd) = std::fs::read_dir(self.dir.join("pbf")) {
            for e in rd.flatten() {
                if !keep_pbf.contains(&e.path()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

/// Regions added during the job still need tiles or road data.
fn has_work(s: &Snapshot) -> bool {
    s.regions
        .iter()
        .filter(|r| !r.removed)
        .any(|r| r.status == RegionStatus::Pending || (s.routing && !r.pbf_done))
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
