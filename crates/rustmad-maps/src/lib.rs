//! rustmad maps component: region catalog, VersaTiles extracts, PMTiles serving.
//! Spec: `docs/superpowers/specs/2026-11-30-maps-design.md`.

pub mod assets;
pub mod blockages;
pub mod buildproc;
pub mod catalog;
pub mod config;
pub mod error;
pub mod estimate;
pub use rustmad_component::fetch;
pub mod geo;
pub mod graph;
pub mod http;
pub mod job;
pub mod manifest;
pub mod mcp;
pub mod pbf;
pub mod print;
pub mod progress;
pub mod route;
pub mod sea;
pub mod selection;
pub mod tiles;
pub mod ui;

use catalog::Region;
use config::Config;
use error::MapsError;
use job::{EventSink, Jobs, NoEvents};
use selection::Selection;
use serde::Serialize;
use std::sync::{Arc, RwLock};
use tiles::TileStore;

/// State of the last catalog refresh.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase", tag = "state", content = "reason")]
pub enum Refresh {
    #[default]
    Idle,
    Running,
    Failed(String),
}

/// Shared state of the service.
pub struct AppState {
    pub cfg: Config,
    pub tiles: Arc<TileStore>,
    pub jobs: Arc<Jobs>,
    pub catalog: RwLock<Vec<Region>>,
    pub refresh: RwLock<Refresh>,
    lang: RwLock<String>,
    /// At most two routes are computed at once (CPU).
    route_slots: Arc<tokio::sync::Semaphore>,
    /// Serializes blockage list changes (read-modify-write of the file).
    blockage_lock: std::sync::Mutex<()>,
    /// Depth grids for the sea check (empty until the depth download exists).
    depths: Arc<sea::depth::Depths>,
}

/// A route point: `[lon, lat]` or a place name (the best search hit is used).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum PointArg {
    Coord([f64; 2]),
    Name(String),
}

/// Place names → coordinates of the best hit.
fn resolve(r: &route::Router, points: &[PointArg]) -> Result<Vec<[f64; 2]>, route::RouteError> {
    points
        .iter()
        .map(|p| match p {
            PointArg::Coord(c) => Ok(*c),
            PointArg::Name(n) => r
                .find_place(n, 1)
                .first()
                .map(|h| [h.lon, h.lat])
                .ok_or_else(|| route::RouteError::UnknownPlace(n.chars().take(80).collect())),
        })
        .collect()
}

/// Radius of a sea places search around a point.
pub const SEA_NEAR_M: f64 = 10_000.0;

/// A sea check request: points and the boat; a profile gives the defaults.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SeaCheckRequest {
    pub points: Vec<PointArg>,
    #[serde(default)]
    pub profile: Option<sea::check::Profile>,
    pub draft_m: f64,
    pub speed_kn: Option<f64>,
    pub margin_m: Option<f64>,
    pub hazard_m: Option<f64>,
}

impl SeaCheckRequest {
    /// The boat: profile defaults with the given values on top.
    pub fn boat(&self) -> Result<sea::check::Boat, SeaError> {
        let mut b = sea::check::Boat::profile(
            self.profile.unwrap_or(sea::check::Profile::Beginner),
            self.draft_m,
        );
        if let Some(v) = self.speed_kn {
            b.speed_kn = v;
        }
        if let Some(v) = self.margin_m {
            b.margin_m = v;
        }
        if let Some(v) = self.hazard_m {
            b.hazard_m = v;
        }
        let ok = |v: f64, lo: f64, hi: f64| v.is_finite() && (lo..=hi).contains(&v);
        if !ok(b.draft_m, 0.0, 30.0)
            || !ok(b.speed_kn, 0.1, 60.0)
            || !ok(b.margin_m, 0.0, 20.0)
            || !ok(b.hazard_m, 0.0, 5000.0)
        {
            return Err(SeaError::Invalid(
                "boat: draft 0–30 m, speed 0.1–60 kn, margin 0–20 m, hazard distance 0–5000 m"
                    .into(),
            ));
        }
        Ok(b)
    }
}

/// The answer of a sea check.
#[derive(Debug, Clone, Serialize)]
pub struct SeaCheck {
    pub legs: Vec<sea::check::LegReport>,
    pub boat: sea::check::Boat,
    /// Data sources and their notes, for the attribution line.
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SeaError {
    NotReady,
    Invalid(String),
}

impl std::fmt::Display for SeaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SeaError::NotReady => f.write_str("sea data not downloaded (tick Sea in Regions)"),
            SeaError::Invalid(m) => f.write_str(m),
        }
    }
}

/// The current year with its fraction (for the magnetic model).
fn decimal_year() -> f64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    1970.0 + secs / 31_556_952.0
}

/// A route request: `[lon, lat]` points in order and the settings.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RouteRequest {
    pub points: Vec<PointArg>,
    #[serde(default)]
    pub settings: route::Settings,
    /// Settings to count violations against (analysis only); default: `settings`.
    #[serde(default)]
    pub judge_settings: Option<route::Settings>,
}

/// Size estimate of a selection.
#[derive(Debug, Clone, Serialize)]
pub struct Estimate {
    pub regions: Vec<String>,
    pub bytes: u64,
    pub free: u64,
}

impl AppState {
    /// No events (tests, no broker).
    pub fn new(cfg: Config) -> Self {
        Self::with_sink(cfg, Arc::new(NoEvents), fetch::FetchClient::offline("maps"))
    }

    pub fn with_sink(
        cfg: Config,
        sink: Arc<dyn EventSink>,
        fetch: Arc<fetch::FetchClient>,
    ) -> Self {
        let tiles = Arc::new(TileStore::default());
        let jobs = Jobs::new(&cfg, tiles.clone(), sink, fetch);
        jobs.recover();
        // Stored sea data: small, loaded at once.
        if let Ok(d) = sea::store::load(&cfg.dir) {
            *jobs.sea().write().unwrap() = Some(Arc::new(d));
        }
        // A stored graph: build the CCH in the background (about a second per country).
        let slot = jobs.router();
        let dir = cfg.dir.clone();
        let limit = buildproc::limit_bytes(cfg.graph_memory_gb);
        std::thread::spawn(move || {
            // A graph too large for the limit is not loaded: it would take the host's memory.
            if let Some(reason) = buildproc::serve_check(&dir, limit) {
                eprintln!("rustmad-maps: {reason}");
                return;
            }
            if let Ok((g, order)) = graph::load(&dir) {
                let (r, _) = route::Router::new(g, Some(order));
                r.set_blockages(&blockages::load(&dir));
                *slot.write().unwrap() = Some(Arc::new(r));
            }
        });
        let catalog = catalog::load(&cfg).unwrap_or_else(|e| {
            eprintln!("rustmad-maps: {e}; update the catalog");
            Vec::new()
        });
        AppState {
            cfg,
            tiles,
            jobs,
            catalog: RwLock::new(catalog),
            refresh: RwLock::new(Refresh::Idle),
            lang: RwLock::new("en".into()),
            route_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            blockage_lock: std::sync::Mutex::new(()),
            depths: Arc::new(sea::depth::Depths(Vec::new())),
        }
    }

    /// Application language (from the core over MQTT); `en` without a broker.
    pub fn lang(&self) -> String {
        self.lang.read().unwrap().clone()
    }

    pub fn set_lang(&self, lang: &str) {
        *self.lang.write().unwrap() = lang.to_string();
    }

    /// Route on a blocking thread (customizing a new metric takes up to a second).
    pub async fn route(&self, req: RouteRequest) -> Result<route::Route, route::RouteError> {
        let r = self.router().ok_or(route::RouteError::NotReady)?;
        if req.points.len() > route::MAX_POINTS {
            return Err(route::RouteError::TooManyPoints);
        }
        // The permit lives inside the blocking task: a dropped request does not free it early.
        let permit = self
            .route_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| route::RouteError::NotReady)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let pts = resolve(&r, &req.points)?;
            r.route(&pts, &req.settings)
        })
        .await
        .unwrap_or(Err(route::RouteError::NoRoute))
    }

    /// Route with the chokepoint report (fallback routes: up to several seconds).
    pub async fn report(&self, req: RouteRequest) -> Result<route::Report, route::RouteError> {
        let r = self.router().ok_or(route::RouteError::NotReady)?;
        if req.points.len() > route::MAX_POINTS {
            return Err(route::RouteError::TooManyPoints);
        }
        let permit = self
            .route_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| route::RouteError::NotReady)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let pts = resolve(&r, &req.points)?;
            r.report(&pts, &req.settings)
        })
        .await
        .unwrap_or(Err(route::RouteError::NoRoute))
    }

    /// The route report and its per-stretch analysis.
    pub async fn report_and_analysis(
        &self,
        req: RouteRequest,
    ) -> Result<(route::Report, route::Analysis), route::RouteError> {
        let r = self.router().ok_or(route::RouteError::NotReady)?;
        if req.points.len() > route::MAX_POINTS {
            return Err(route::RouteError::TooManyPoints);
        }
        let permit = self
            .route_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| route::RouteError::NotReady)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let pts = resolve(&r, &req.points)?;
            let judge = req.judge_settings.as_ref().unwrap_or(&req.settings);
            r.report_and_analysis_judged(&pts, &req.settings, judge)
        })
        .await
        .unwrap_or(Err(route::RouteError::NoRoute))
    }

    /// Detour candidates around the violating stretches (judged by `judge_settings`).
    pub async fn alternatives(
        &self,
        req: RouteRequest,
    ) -> Result<Vec<route::Candidate>, route::RouteError> {
        let r = self.router().ok_or(route::RouteError::NotReady)?;
        if req.points.len() > route::MAX_POINTS {
            return Err(route::RouteError::TooManyPoints);
        }
        let permit = self
            .route_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| route::RouteError::NotReady)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let pts = resolve(&r, &req.points)?;
            let judge = req.judge_settings.as_ref().unwrap_or(&req.settings);
            r.alternatives(&pts, &req.settings, judge, route::ALT_MAX)
        })
        .await
        .unwrap_or(Err(route::RouteError::NoRoute))
    }

    /// Route sheet on a blocking thread (it includes the chokepoint report).
    pub async fn sheet(&self, req: RouteRequest) -> Result<route::Sheet, route::RouteError> {
        let r = self.router().ok_or(route::RouteError::NotReady)?;
        if req.points.len() > route::MAX_POINTS {
            return Err(route::RouteError::TooManyPoints);
        }
        let permit = self
            .route_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| route::RouteError::NotReady)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let pts = resolve(&r, &req.points)?;
            r.sheet(&pts, &req.settings)
        })
        .await
        .unwrap_or(Err(route::RouteError::NoRoute))
    }

    pub fn blockages(&self) -> Vec<blockages::Blockage> {
        blockages::load(&self.cfg.dir)
    }

    /// Add a blockage: validate, store, apply to the router.
    pub fn add_blockage(
        &self,
        mut b: blockages::Blockage,
    ) -> Result<blockages::Blockage, MapsError> {
        let _g = self.blockage_lock.lock().unwrap();
        b.id = blockages::new_id();
        let mut list = blockages::load(&self.cfg.dir);
        list.push(b.clone());
        blockages::save(&self.cfg.dir, &list)?;
        if let Some(r) = self.router() {
            r.set_blockages(&list);
        }
        Ok(b)
    }

    /// Remove a blockage by id; false if there is none.
    pub fn remove_blockage(&self, id: &str) -> Result<bool, MapsError> {
        let _g = self.blockage_lock.lock().unwrap();
        let mut list = blockages::load(&self.cfg.dir);
        let n = list.len();
        list.retain(|b| b.id != id);
        if list.len() == n {
            return Ok(false);
        }
        blockages::save(&self.cfg.dir, &list)?;
        if let Some(r) = self.router() {
            r.set_blockages(&list);
        }
        Ok(true)
    }

    /// Place search (needs the routing layer: places come from the road data).
    pub fn find_place(
        &self,
        q: &str,
        limit: usize,
    ) -> Result<Vec<route::PlaceHit>, route::RouteError> {
        let r = self.router().ok_or(route::RouteError::NotReady)?;
        Ok(r.find_place(q, limit.clamp(1, 50)))
    }

    /// The sea data, once extracted or loaded.
    pub fn sea(&self) -> Option<Arc<sea::SeaData>> {
        self.jobs.sea().read().unwrap().clone()
    }

    /// Check a hand-made sea route leg by leg.
    pub async fn sea_check(&self, req: SeaCheckRequest) -> Result<SeaCheck, SeaError> {
        let sea = self.sea().ok_or(SeaError::NotReady)?;
        if req.points.len() < 2 {
            return Err(SeaError::Invalid("give at least two points".into()));
        }
        if req.points.len() > route::MAX_POINTS {
            return Err(SeaError::Invalid(format!(
                "at most {} points",
                route::MAX_POINTS
            )));
        }
        let boat = req.boat()?;
        let router = self.router();
        let points = req
            .points
            .iter()
            .map(|p| match p {
                PointArg::Coord(c) => Ok(*c),
                PointArg::Name(n) => sea
                    .find(n, None, 1)
                    .first()
                    .map(|o| [o.lon, o.lat])
                    .or_else(|| {
                        let r = router.as_ref()?;
                        r.find_place(n, 1).first().map(|h| [h.lon, h.lat])
                    })
                    .ok_or_else(|| {
                        SeaError::Invalid(format!(
                            "unknown place: {}",
                            n.chars().take(80).collect::<String>()
                        ))
                    }),
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (i, p) in points.iter().enumerate() {
            if !(p[0].is_finite()
                && p[1].is_finite()
                && (-180.0..=180.0).contains(&p[0])
                && (-90.0..=90.0).contains(&p[1]))
            {
                return Err(SeaError::Invalid(format!(
                    "point {}: give [lon, lat] with lon −180…180, lat −90…90",
                    i + 1
                )));
            }
        }
        for (i, w) in points.windows(2).enumerate() {
            let nm = sea::check::leg_nm(w[0], w[1]);
            if nm > sea::check::MAX_LEG_NM {
                return Err(SeaError::Invalid(format!(
                    "leg {}→{} is {nm:.0} NM: split it into legs of at most {:.0} NM",
                    i + 1,
                    i + 2,
                    sea::check::MAX_LEG_NM
                )));
            }
        }
        let depths = self.depths.clone();
        let b = boat.clone();
        // Shares the CPU slots with routes; the permit lives inside the blocking task.
        let permit = self
            .route_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| SeaError::Invalid("service is stopping".into()))?;
        let legs = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            sea::check::check(&points, &b, &depths, &sea, decimal_year())
        })
        .await
        .map_err(|e| SeaError::Invalid(e.to_string()))?;
        let mut sources = vec![
            "Sea objects and coastline: OpenStreetMap / OpenSeaMap contributors (ODbL)".to_string(),
            "Magnetic variation: WMM2025 (NOAA NCEI / BGS)".to_string(),
        ];
        if self.depths.0.is_empty() {
            sources.push("Depth: no depth data downloaded".into());
        }
        Ok(SeaCheck {
            legs,
            boat,
            sources,
        })
    }

    /// Sea places by name (`q`) or near a `[lon, lat]` point, optionally of one kind.
    pub fn sea_places(
        &self,
        q: Option<&str>,
        near: Option<[f64; 2]>,
        kind: Option<sea::SeaKind>,
        limit: usize,
    ) -> Result<Vec<sea::SeaObject>, SeaError> {
        let sea = self.sea().ok_or(SeaError::NotReady)?;
        let limit = limit.clamp(1, 50);
        let hits: Vec<&sea::SeaObject> = match (q, near) {
            (Some(q), _) => sea.find(q, kind, limit),
            (None, Some([lon, lat])) => sea
                .near(lat, lon, SEA_NEAR_M)
                .into_iter()
                .filter(|o| kind.is_none_or(|k| o.kind == k))
                .take(limit)
                .collect(),
            (None, None) => return Err(SeaError::Invalid("give q or near".into())),
        };
        Ok(hits.into_iter().cloned().collect())
    }

    /// The router, once a graph is built or loaded.
    pub fn router(&self) -> Option<Arc<route::Router>> {
        self.jobs.router().read().unwrap().clone()
    }

    /// Node sync: the regions this node holds (tiles done), with their files.
    pub fn sync_regions(&self) -> serde_json::Value {
        let snap = self.jobs.snapshot();
        let mut regions: Vec<serde_json::Value> = snap
            .regions
            .iter()
            .filter(|r| r.status == job::RegionStatus::Done && !r.removed)
            .map(|r| {
                let stem = catalog::file_stem(&r.id);
                let pbf = format!("pbf/{stem}.osm.pbf");
                let has_pbf = self.cfg.dir.join(&pbf).is_file();
                serde_json::json!({
                    "id": r.id,
                    "tiles": format!("tiles/{stem}.pmtiles"),
                    "pbf": if has_pbf { Some(pbf) } else { None },
                })
            })
            .collect();
        regions.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        serde_json::json!({
            "max_zoom": snap.max_zoom,
            "routing": snap.routing,
            "sea": snap.sea,
            "running": snap.state == job::JobState::Running,
            "regions": regions,
        })
    }

    /// Node sync: region files of `req.regions` are in place; add them to the selection
    /// and run the job without network (`Jobs::start_offline`). A node that already
    /// holds regions at another zoom refuses (409): tiles of two zooms do not mix.
    pub fn sync_adopt(&self, req: &SyncAdopt) -> Result<(), MapsError> {
        let snap = self.jobs.snapshot();
        let held = snap
            .regions
            .iter()
            .any(|r| r.status == job::RegionStatus::Done && !r.removed);
        if held && snap.max_zoom != req.max_zoom {
            return Err(MapsError::Conflict(format!(
                "this node has maps at zoom {}, the other node at {}",
                snap.max_zoom, req.max_zoom
            )));
        }
        if self.catalog().is_empty() {
            if let Ok(c) = catalog::load(&self.cfg) {
                *self.catalog.write().unwrap() = c;
            }
        }
        let old = Selection::load(&self.cfg.dir)?;
        let mut sel = Selection {
            regions: old.regions.clone(),
            max_zoom: req.max_zoom,
            routing: old.routing || req.routing,
            sea: old.sea || req.sea,
        };
        if !held {
            sel.regions.clear();
        }
        for id in &req.regions {
            if !sel.regions.contains(id) {
                sel.regions.push(id.clone());
            }
        }
        self.jobs.start_offline(sel, &self.catalog())
    }

    pub fn catalog(&self) -> Vec<Region> {
        self.catalog.read().unwrap().clone()
    }

    pub fn estimate(&self, sel: &Selection) -> Result<Estimate, MapsError> {
        let cat = self.catalog();
        sel.validate(&cat)?;
        let regions = catalog::expand(&cat, &sel.regions);
        let picked: Vec<&Region> = cat.iter().filter(|r| regions.contains(&r.id)).collect();
        std::fs::create_dir_all(&self.cfg.dir)?;
        Ok(Estimate {
            bytes: estimate::estimate(&picked, sel.max_zoom, &self.cfg.ratio),
            free: estimate::free_bytes(&self.cfg.dir)?,
            regions,
        })
    }

    /// Validate and store a new selection (also during a job: "Download" adds it).
    pub fn select(&self, sel: &Selection) -> Result<Estimate, MapsError> {
        let e = self.estimate(sel)?;
        sel.save(&self.cfg.dir)?;
        Ok(e)
    }

    /// Start the download of the stored selection.
    pub fn download(&self, confirm: bool) -> Result<(), MapsError> {
        let sel = Selection::load(&self.cfg.dir)?;
        self.jobs.start(sel, &self.catalog(), confirm)
    }

    /// Refresh the catalog in the background.
    pub fn refresh_catalog(self: &Arc<Self>) -> Result<(), MapsError> {
        {
            let mut r = self.refresh.write().unwrap();
            if *r == Refresh::Running {
                return Err(MapsError::Busy);
            }
            *r = Refresh::Running;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let next = match catalog::refresh(&me.cfg)
                .await
                .and_then(|_| catalog::load(&me.cfg))
            {
                Ok(c) => {
                    *me.catalog.write().unwrap() = c;
                    Refresh::Idle
                }
                Err(e) => Refresh::Failed(e.to_string()),
            };
            *me.refresh.write().unwrap() = next;
        });
        Ok(())
    }
}

/// `1.5 MB`, `320 KB`, `2.1 GB`.
pub fn human_bytes(b: u64) -> String {
    const K: f64 = 1000.0;
    let f = b as f64;
    if f >= K * K * K {
        format!("{:.1} GB", f / (K * K * K))
    } else if f >= K * K {
        format!("{:.1} MB", f / (K * K))
    } else {
        format!("{:.0} KB", (f / K).max(1.0))
    }
}

/// Body of `POST /api/sync/adopt`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct SyncAdopt {
    pub regions: Vec<String>,
    pub max_zoom: u8,
    #[serde(default)]
    pub routing: bool,
    #[serde(default)]
    pub sea: bool,
}
