//! rustmad maps component: region catalog, VersaTiles extracts, PMTiles serving.
//! Spec: `docs/superpowers/specs/2026-11-30-maps-design.md`.

pub mod assets;
pub mod blockages;
pub mod buildproc;
pub mod catalog;
pub mod config;
pub mod error;
pub mod estimate;
pub mod fetch;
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

/// A route request: `[lon, lat]` points in order and the settings.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RouteRequest {
    pub points: Vec<PointArg>,
    #[serde(default)]
    pub settings: route::Settings,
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
        Self::with_sink(cfg, Arc::new(NoEvents), fetch::FetchClient::offline())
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

    /// The router, once a graph is built or loaded.
    pub fn router(&self) -> Option<Arc<route::Router>> {
        self.jobs.router().read().unwrap().clone()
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
