//! Routing on the road graph with CCH: per-request settings become arc weights (travel
//! time × factors); a customized metric per settings set is cached.

use crate::graph::{
    haversine, RoadGraph, CLASS_MOTORWAY, CLASS_PRIMARY, CLASS_TRUNK, FLAG_BORDER, FLAG_BRIDGE,
    FLAG_FERRY, FLAG_TOLL, FLAG_TRACK, FLAG_TUNNEL,
};
use cch::{Cch, Metric, INF_WEIGHT};
use rstar::{primitives::GeomWithData, RTree};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// A point farther than this from every road node is refused.
pub const MAX_SNAP_M: f64 = 5_000.0;
/// Most points in one request (each leg is a CCH query).
pub const MAX_POINTS: usize = 25;
/// Bridges shorter than this are not chokepoints.
pub const MIN_BRIDGE_M: u64 = 150;
/// Fallback routes are computed for at most this many chokepoints.
pub const MAX_FALLBACKS: usize = 10;
/// Cached metrics (customization ≈ 0.1 s per country).
const CACHE: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Allow,
    Little,
    Strong,
    Forbid,
}

impl Level {
    /// Factor ×1, ×2, ×5; `None` — forbidden.
    fn factor(self) -> Option<u32> {
        match self {
            Level::Allow => Some(1),
            Level::Little => Some(2),
            Level::Strong => Some(5),
            Level::Forbid => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub motorway: Level,
    pub trunk: Level,
    pub primary: Level,
    pub ferry: Level,
    pub tunnel: Level,
    pub bridge: Level,
    pub track: Level,
    /// Roads inside zones around populated places.
    pub people: Level,
}

/// Zone radius around a place: `(population / 1000)^0.4` km, 0.5…15 km.
pub fn zone_radius_m(population: u64) -> f64 {
    ((population as f64 / 1000.0).powf(0.4) * 1000.0).clamp(500.0, 15_000.0)
}

/// Population of a place for its zone: the OSM `population`, else an estimate by kind
/// (most villages and hamlets have no `population` tag).
pub fn effective_population(kind: &str, population: u64) -> u64 {
    if population > 0 {
        return population;
    }
    match kind {
        "city" => 50_000,
        "suburb" => 10_000,
        "town" => 5_000,
        "village" => 300,
        "hamlet" => 50,
        _ => 0,
    }
}

/// Weight of a place by its size: `(log10(population) − 1) / 5`, 0.1…1 (hamlet of 50 ≈ 0.14,
/// village of 300 ≈ 0.3, town of 5 000 ≈ 0.54, city of 100 000 = 0.8, 1 000 000 = 1).
/// A village centre then costs far less than a city's outskirts.
pub fn place_weight(population: u64) -> f64 {
    (((population.max(1) as f64).log10() - 1.0) / 5.0).clamp(0.1, 1.0)
}

/// Closeness of every arc to populated places, 0…255. At a point: the place weight
/// (`place_weight`) within half the zone radius of a place, falling linearly to 0 at the
/// radius; the largest over the places. An arc gets the mean along its length (sampled every ≤ 100 m), so a long arc
/// that only touches a zone gets little.
fn people_closeness(g: &RoadGraph) -> Vec<u8> {
    use rstar::AABB;
    /// A place zone's box with (lat, lon, radius m, weight).
    type Zone = GeomWithData<rstar::primitives::Rectangle<[f64; 2]>, (f64, f64, f64, f64)>;
    const STEP_M: f64 = 100.0;
    let zones: Vec<Zone> = g
        .places
        .iter()
        .filter_map(|p| {
            let pop = effective_population(&p.kind, p.population);
            (pop > 0).then(|| {
                let r = zone_radius_m(pop);
                let dlat = r / 111_320.0;
                let dlon = dlat / p.lat.to_radians().cos().max(0.01);
                GeomWithData::new(
                    rstar::primitives::Rectangle::from_corners(
                        [p.lon - dlon, p.lat - dlat],
                        [p.lon + dlon, p.lat + dlat],
                    ),
                    (p.lat, p.lon, r, place_weight(pop)),
                )
            })
        })
        .collect();
    if zones.is_empty() {
        return vec![0; g.head.len()];
    }
    let tree = RTree::bulk_load(zones);
    let at = |lat: f64, lon: f64| -> f64 {
        tree.locate_in_envelope_intersecting(&AABB::from_point([lon, lat]))
            .map(|z| {
                let (plat, plon, r, w) = z.data;
                w * ((r - haversine(plat, plon, lat, lon)) / (r / 2.0)).clamp(0.0, 1.0)
            })
            .fold(0.0, f64::max)
    };
    (0..g.head.len())
        .map(|a| {
            let (s, e) = (
                g.arc_geom_first[a] as usize,
                g.arc_geom_first[a + 1] as usize,
            );
            let pt = |k: usize| (g.geom_lat[k] as f64, g.geom_lon[k] as f64);
            let (mut sum, mut len) = (0.0, 0.0);
            for k in s..e.saturating_sub(1) {
                let (p, q) = (pt(k), pt(k + 1));
                let d = haversine(p.0, p.1, q.0, q.1);
                let n = (d / STEP_M).ceil().max(1.0) as usize;
                for i in 0..n {
                    let t = (i as f64 + 0.5) / n as f64;
                    sum += d / n as f64 * at(p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
                }
                len += d;
            }
            let c = if len > 0.0 {
                sum / len
            } else {
                at(pt(s).0, pt(s).1)
            };
            (c * 255.0).round() as u8
        })
        .collect()
}

/// A zone around a populated place (the "people" map layer).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PeopleZone {
    pub lon: f64,
    pub lat: f64,
    pub radius_m: f64,
    pub name: String,
    pub population: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Route {
    /// `[lon, lat]` points.
    pub geometry: Vec<[f64; 2]>,
    pub length_m: u64,
    pub time_s: u64,
    pub bridges: u32,
    pub tunnels: u32,
    pub ferries: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fallback {
    /// Extra length and time of the route with this chokepoint forbidden.
    pub extra_m: i64,
    pub extra_s: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chokepoint {
    /// `bridge`, `tunnel`, `ferry`, `border`, `toll`.
    pub kind: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub length_m: u64,
    /// None with `fallback_checked` — no way around.
    pub fallback: Option<Fallback>,
    pub fallback_checked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaceHit {
    pub name: String,
    pub kind: String,
    pub population: u64,
    pub lat: f64,
    pub lon: f64,
}

/// A part of the route on one road.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Leg {
    pub road: String,
    pub start_km: f64,
    pub length_m: u64,
    /// Initial bearing from the start to the end of the leg, degrees.
    pub bearing: f64,
    pub time_s: u64,
    /// `[lon, lat]` of the leg start.
    pub start: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaceOnRoute {
    pub name: String,
    pub population: u64,
    pub kind: String,
    pub at_km: f64,
    /// Distance from the route.
    pub off_m: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sheet {
    pub route: Route,
    pub legs: Vec<Leg>,
    pub places: Vec<PlaceOnRoute>,
    pub chokepoints: Vec<Chokepoint>,
}

/// Places within this distance of the route go on the sheet.
pub const SHEET_PLACE_M: f64 = 2_000.0;

/// Per-stretch facts of a route for a reviewer (people, road classes, settings broken).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Analysis {
    pub totals: Totals,
    pub towns: Vec<TownHit>,
    pub stretches: Vec<Stretch>,
    pub chokepoints: Vec<Chokepoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Totals {
    pub time_min: f64,
    pub length_km: f64,
    pub people_km: f64,
    pub km_by_class: std::collections::BTreeMap<String, f64>,
    pub chokepoints: std::collections::BTreeMap<String, u32>,
    /// Stretches with a non-empty `violates`.
    pub violations: u32,
    /// Kilometres that break the settings (`Stretch::violating_km`; stable when a via
    /// point splits a stretch).
    pub violation_km: f64,
}

/// A town (2 000+) whose inner half-zone the route enters.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TownHit {
    pub name: String,
    pub population: u64,
    pub km_inside: f64,
    pub entry: [f64; 2],
}

/// A run of arcs of one road class.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stretch {
    pub from_km: f64,
    pub to_km: f64,
    pub class: String,
    pub people_km: f64,
    /// Kilometres through people (arcs with closeness ≥ 0.3).
    pub hot_km: f64,
    pub start: [f64; 2],
    pub end: [f64; 2],
    /// Settings this stretch breaks or strains: `"motorway strong"`, `"people strong"`.
    pub violates: Vec<String>,
}

impl Stretch {
    /// Kilometres of this stretch that break the settings: all of it for a road class
    /// the user avoids, only the km through people for the people setting.
    pub fn violating_km(&self) -> f64 {
        if self.violates.iter().any(|v| !v.starts_with("people")) {
            self.to_km - self.from_km
        } else if self.violates.is_empty() {
            0.0
        } else {
            self.hot_km
        }
    }
}

/// Stretches shorter than this merge into a neighbour.
const MIN_STRETCH_KM: f64 = 0.5;
/// At most this many stretches in an analysis.
const MAX_STRETCHES: usize = 200;
/// Towns from this population are listed.
const TOWN_MIN_POP: u64 = 2_000;
/// Arc closeness (0…1, already weighted by place size) from which an arc counts as
/// "through people": about the inner zone of a village of 300 and more.
const PEOPLE_VIOLATION: f64 = 0.3;
/// A stretch strains the people setting with at least this much such arcs (km): a mean
/// over a long stretch would hide a short pass through a centre.
const PEOPLE_HOT_KM: f64 = 0.2;

/// Name of a road class (`CLASS_*`).
pub fn class_name(c: u8) -> &'static str {
    [
        "motorway",
        "trunk",
        "primary",
        "secondary",
        "tertiary",
        "minor",
        "service",
        "track",
        "ferry",
    ]
    .get(c as usize)
    .copied()
    .unwrap_or("other")
}

fn class_level(s: &Settings, class: &str) -> Option<Level> {
    Some(match class {
        "motorway" => s.motorway,
        "trunk" => s.trunk,
        "primary" => s.primary,
        "ferry" => s.ferry,
        "track" => s.track,
        _ => return None,
    })
}

fn level_name(l: Level) -> &'static str {
    match l {
        Level::Allow => "allow",
        Level::Little => "little",
        Level::Strong => "strong",
        Level::Forbid => "forbid",
    }
}

/// A detour candidate: the user's points plus one via point beside a violating stretch.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Candidate {
    pub label: String,
    pub points: Vec<[f64; 2]>,
    pub analysis: Analysis,
}

/// Via points this far to each side of a violating stretch.
const ALT_OFFSETS_KM: [f64; 2] = [5.0, 10.0];
/// Candidates around this many violating stretches (most people-km first).
const ALT_STRETCHES: usize = 2;
/// At most this many candidates.
pub const ALT_MAX: usize = 8;

/// The violating stretches that get detour candidates: most km breaking the settings
/// first ("better" is decided by them), then more people-km.
pub fn worst_stretches(stretches: &[Stretch], n: usize) -> Vec<&Stretch> {
    let mut bad: Vec<&Stretch> = stretches
        .iter()
        .filter(|x| !x.violates.is_empty())
        .collect();
    bad.sort_by(|a, b| {
        b.violating_km()
            .total_cmp(&a.violating_km())
            .then(b.people_km.total_cmp(&a.people_km))
    });
    bad.truncate(n);
    bad
}

fn flat_km(a: [f64; 2], b: [f64; 2]) -> f64 {
    let k = ((a[1] + b[1]) / 2.0).to_radians().cos();
    ((b[0] - a[0]) * k).hypot(b[1] - a[1]) * 111.32
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub route: Route,
    pub chokepoints: Vec<Chokepoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RouteError {
    #[error("no road near point {0}")]
    NoRoadNear(usize),
    #[error("no route")]
    NoRoute,
    #[error(
        "the points are not joined by the downloaded roads (a region between them is missing?)"
    )]
    NotConnected,
    #[error("routing is not ready")]
    NotReady,
    #[error("at least two points are needed")]
    TooFewPoints,
    #[error("at most 25 points")]
    TooManyPoints,
    #[error("at most 24 points for detours")]
    TooManyForDetours,
    #[error("a route point is inside the blockage \"{0}\"")]
    Blocked(String),
    #[error("unknown place: {0}")]
    UnknownPlace(String),
}

type NodePoint = GeomWithData<[f64; 2], u32>;
/// Arc weights and the metric customized from them.
type Weighted = Arc<(Vec<u32>, Metric)>;

/// Nodes of the largest strongly connected component (iterative Kosaraju): a route can
/// enter and leave each of them. Snapping prefers them (no one-way traps, no yards).
pub fn main_component(g: &RoadGraph) -> Vec<bool> {
    let n = g.node_count();
    // Pass 1: finish order on the forward graph.
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    for s in 0..n {
        if seen[s] {
            continue;
        }
        seen[s] = true;
        let mut stack = vec![(s as u32, g.first_out[s])];
        while let Some(&mut (v, ref mut next)) = stack.last_mut() {
            if *next < g.first_out[v as usize + 1] {
                let w = g.head[*next as usize];
                *next += 1;
                if !seen[w as usize] {
                    seen[w as usize] = true;
                    stack.push((w, g.first_out[w as usize]));
                }
            } else {
                order.push(v);
                stack.pop();
            }
        }
    }
    // Reverse graph in CSR.
    let tails = g.tails();
    let mut rfirst = vec![0u32; n + 1];
    for &h in &g.head {
        rfirst[h as usize + 1] += 1;
    }
    for i in 0..n {
        rfirst[i + 1] += rfirst[i];
    }
    let mut fill = rfirst.clone();
    let mut rhead = vec![0u32; g.head.len()];
    for (a, &h) in g.head.iter().enumerate() {
        rhead[fill[h as usize] as usize] = tails[a];
        fill[h as usize] += 1;
    }
    // Pass 2: components on the reverse graph in reverse finish order.
    let mut comp = vec![u32::MAX; n];
    let mut sizes: Vec<usize> = Vec::new();
    for &s in order.iter().rev() {
        if comp[s as usize] != u32::MAX {
            continue;
        }
        let c = sizes.len() as u32;
        let mut size = 0;
        let mut stack = vec![s];
        comp[s as usize] = c;
        while let Some(v) = stack.pop() {
            size += 1;
            for a in rfirst[v as usize]..rfirst[v as usize + 1] {
                let w = rhead[a as usize];
                if comp[w as usize] == u32::MAX {
                    comp[w as usize] = c;
                    stack.push(w);
                }
            }
        }
        sizes.push(size);
    }
    let best = sizes
        .iter()
        .enumerate()
        .max_by_key(|(_, s)| **s)
        .map(|(i, _)| i as u32);
    comp.iter().map(|&c| Some(c) == best).collect()
}

pub struct Router {
    g: RoadGraph,
    cch: Cch,
    nodes: RTree<NodePoint>,
    /// Node is in the largest strongly connected component.
    main: Vec<bool>,
    /// Closeness of the arc to populated places, 0…255 (`people_closeness`).
    people: Vec<u8>,
    /// Travel time in deciseconds per arc (no factors).
    time_ds: Vec<u32>,
    cache: Mutex<Vec<((Settings, u64), Weighted)>>,
    /// Blocked arcs and the blockage list version (part of the cache key).
    blocked: std::sync::RwLock<(u64, Vec<bool>, Vec<crate::blockages::Blockage>)>,
    customized: Mutex<usize>,
}

impl Router {
    /// Build the CCH. `order` — a stored contraction order (else computed: the slow step).
    /// Returns the router and the order (to store with the graph).
    pub fn new(g: RoadGraph, order: Option<Vec<u32>>) -> (Router, Vec<u32>) {
        let time_ds: Vec<u32> = g
            .arc_len_m
            .iter()
            .zip(&g.arc_speed)
            .map(|(&l, &v)| {
                ((l as u64 * 36) / v.max(1) as u64).clamp(1, (INF_WEIGHT / 64) as u64) as u32
            })
            .collect();
        let order = order
            .filter(|o| o.len() == g.node_count())
            .unwrap_or_else(|| {
                cch::inertial_order(
                    g.node_count() as u32,
                    &g.tails(),
                    &g.head,
                    &g.node_lat,
                    &g.node_lon,
                )
            });
        let graph = cch::graph::Graph {
            first_out: g.first_out.clone(),
            head: g.head.clone(),
            weight: time_ds.clone(),
        };
        let cch = Cch::build(&graph, &order);
        let pts: Vec<NodePoint> = (0..g.node_count())
            .map(|i| GeomWithData::new([g.node_lon[i] as f64, g.node_lat[i] as f64], i as u32))
            .collect();
        let main = main_component(&g);
        let people = people_closeness(&g);
        let r = Router {
            nodes: RTree::bulk_load(pts),
            main,
            people,
            g,
            cch,
            time_ds,
            cache: Mutex::new(Vec::new()),
            blocked: std::sync::RwLock::new((0, Vec::new(), Vec::new())),
            customized: Mutex::new(0),
        };
        (r, order)
    }

    pub fn graph(&self) -> &RoadGraph {
        &self.g
    }

    /// Apply blockages: every arc with a geometry point inside one is forbidden.
    pub fn set_blockages(&self, list: &[crate::blockages::Blockage]) {
        use rstar::AABB;
        let g = &self.g;
        let rects: Vec<GeomWithData<rstar::primitives::Rectangle<[f64; 2]>, usize>> = list
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let dlat = b.radius_m as f64 / 111_320.0;
                let dlon = dlat / b.lat.to_radians().cos().max(0.01);
                GeomWithData::new(
                    rstar::primitives::Rectangle::from_corners(
                        [b.lon - dlon, b.lat - dlat],
                        [b.lon + dlon, b.lat + dlat],
                    ),
                    i,
                )
            })
            .collect();
        let tree = RTree::bulk_load(rects);
        let mut mask = vec![false; g.head.len()];
        if !list.is_empty() {
            for (a, m) in mask.iter_mut().enumerate() {
                let (s, e) = (
                    g.arc_geom_first[a] as usize,
                    g.arc_geom_first[a + 1] as usize,
                );
                *m = (s..e).any(|i| {
                    let p = [g.geom_lon[i] as f64, g.geom_lat[i] as f64];
                    tree.locate_in_envelope_intersecting(&AABB::from_point(p))
                        .any(|r| {
                            let b = &list[r.data];
                            haversine(b.lat, b.lon, p[1], p[0]) <= b.radius_m as f64
                        })
                });
            }
        }
        let mut bl = self.blocked.write().unwrap();
        *bl = (bl.0 + 1, mask, list.to_vec());
        self.cache.lock().unwrap().clear();
    }

    /// Number of customizations so far (cache check).
    pub fn customizations(&self) -> usize {
        *self.customized.lock().unwrap()
    }

    fn weights(&self, s: &Settings) -> Vec<u32> {
        let g = &self.g;
        let bl = self.blocked.read().unwrap();
        let blocked = &bl.1;
        (0..g.head.len())
            .map(|a| {
                let mut f = 1u32;
                let class = g.arc_class[a];
                let flags = g.arc_flags[a];
                let mut levels = Vec::with_capacity(3);
                match class {
                    CLASS_MOTORWAY => levels.push(s.motorway),
                    CLASS_TRUNK => levels.push(s.trunk),
                    CLASS_PRIMARY => levels.push(s.primary),
                    _ => {}
                }
                if flags & FLAG_FERRY != 0 {
                    levels.push(s.ferry);
                }
                if flags & FLAG_TUNNEL != 0 {
                    levels.push(s.tunnel);
                }
                if flags & FLAG_BRIDGE != 0 {
                    levels.push(s.bridge);
                }
                if flags & FLAG_TRACK != 0 {
                    levels.push(s.track);
                }
                // "forbid" is a heavy penalty: start and finish usually lie in towns.
                let full: u64 = match s.people {
                    Level::Allow => 1,
                    Level::Little => 2,
                    Level::Strong => 5,
                    Level::Forbid => 20,
                };
                // Factor 1 … full by closeness: the router prefers roads farther from people.
                let near = self.people.get(a).copied().unwrap_or(0) as u64;
                let people_255 = 255 + (full - 1) * near;
                for l in levels {
                    match l.factor() {
                        Some(x) => f *= x,
                        None => return INF_WEIGHT,
                    }
                }
                if blocked.get(a).copied().unwrap_or(false) {
                    return INF_WEIGHT;
                }
                let w = self.time_ds[a] as u64 * f as u64 * people_255 / 255;
                w.min((INF_WEIGHT - 1) as u64) as u32
            })
            .collect()
    }

    fn metric(&self, s: &Settings) -> Weighted {
        let key = (*s, self.blocked.read().unwrap().0);
        let mut c = self.cache.lock().unwrap();
        if let Some(i) = c.iter().position(|(k, _)| *k == key) {
            let hit = c.remove(i);
            let m = hit.1.clone();
            c.insert(0, hit);
            return m;
        }
        let w = self.weights(s);
        let m = Arc::new((w.clone(), self.cch.customize(&w)));
        *self.customized.lock().unwrap() += 1;
        c.insert(0, (key, m.clone()));
        c.truncate(CACHE);
        m
    }

    /// Nearest graph node to `[lon, lat]` within [`MAX_SNAP_M`].
    /// Prefers a node of the main component; else (an island) the nearest node at all.
    fn snap(&self, p: [f64; 2]) -> Option<u32> {
        let dist = |n: &NodePoint| {
            let [lon, lat] = *n.geom();
            haversine(p[1], p[0], lat, lon)
        };
        let nearest = self
            .nodes
            .nearest_neighbor(&p)
            .filter(|n| dist(n) <= MAX_SNAP_M)?;
        let main = self
            .nodes
            .nearest_neighbor_iter(&p)
            .take_while(|n| dist(n) <= MAX_SNAP_M)
            .take(5_000)
            .find(|n| self.main[n.data as usize]);
        Some(main.unwrap_or(nearest).data)
    }

    /// Check the points and snap them to graph nodes.
    fn prepare(&self, points: &[[f64; 2]]) -> Result<Vec<u32>, RouteError> {
        if points.len() < 2 {
            return Err(RouteError::TooFewPoints);
        }
        if points.len() > MAX_POINTS {
            return Err(RouteError::TooManyPoints);
        }
        {
            let bl = self.blocked.read().unwrap();
            for p in points {
                if let Some(b) =
                    bl.2.iter()
                        .find(|b| haversine(b.lat, b.lon, p[1], p[0]) <= b.radius_m as f64)
                {
                    return Err(RouteError::Blocked(b.label.clone()));
                }
            }
        }
        points
            .iter()
            .enumerate()
            .map(|(i, p)| self.snap(*p).ok_or(RouteError::NoRoadNear(i)))
            .collect()
    }

    /// Route through `points` (`[lon, lat]`) in order.
    pub fn route(&self, points: &[[f64; 2]], s: &Settings) -> Result<Route, RouteError> {
        let ids = self.prepare(points)?;
        let m = self.metric(s);
        Ok(self
            .query(&ids, &m.0, &m.1)
            .map_err(|e| self.why(e, &ids))?
            .0)
    }

    /// `NoRoute` with a point off the main road network → `NotConnected` (the settings are
    /// not the cause: the downloaded roads do not join the points).
    fn why(&self, e: RouteError, ids: &[u32]) -> RouteError {
        match e {
            RouteError::NoRoute if ids.iter().any(|&n| !self.main[n as usize]) => {
                RouteError::NotConnected
            }
            e => e,
        }
    }

    /// The route over snapped nodes with given weights; also the arcs used, in order.
    fn query(
        &self,
        ids: &[u32],
        w: &[u32],
        metric: &Metric,
    ) -> Result<(Route, Vec<usize>), RouteError> {
        let g = &self.g;
        let mut out = Route {
            geometry: Vec::new(),
            length_m: 0,
            time_s: 0,
            bridges: 0,
            tunnels: 0,
            ferries: 0,
        };
        let mut arcs = Vec::new();
        let mut prev_flags = 0u8;
        for leg in ids.windows(2) {
            if leg[0] == leg[1] {
                continue;
            }
            let path = cch::node_path(&self.cch.view(), &metric.view(), leg[0], leg[1])
                .ok_or(RouteError::NoRoute)?;
            for uv in path.windows(2) {
                let (u, v) = (uv[0] as usize, uv[1]);
                let arc = (g.first_out[u]..g.first_out[u + 1])
                    .filter(|&a| g.head[a as usize] == v && w[a as usize] < INF_WEIGHT)
                    .min_by_key(|&a| w[a as usize])
                    .ok_or(RouteError::NoRoute)? as usize;
                arcs.push(arc);
                out.length_m += g.arc_len_m[arc] as u64;
                out.time_s += self.time_ds[arc] as u64;
                let f = g.arc_flags[arc];
                for (bit, n) in [
                    (FLAG_BRIDGE, &mut out.bridges),
                    (FLAG_TUNNEL, &mut out.tunnels),
                    (FLAG_FERRY, &mut out.ferries),
                ] {
                    if f & bit != 0 && prev_flags & bit == 0 {
                        *n += 1;
                    }
                }
                prev_flags = f;
                let (a, b) = (
                    g.arc_geom_first[arc] as usize,
                    g.arc_geom_first[arc + 1] as usize,
                );
                let skip = usize::from(!out.geometry.is_empty());
                out.geometry
                    .extend((a + skip..b).map(|i| [g.geom_lon[i] as f64, g.geom_lat[i] as f64]));
            }
        }
        out.time_s /= 10;
        Ok((out, arcs))
    }

    /// The route plus its chokepoints in order; fallbacks for the biggest ones.
    pub fn report(&self, points: &[[f64; 2]], s: &Settings) -> Result<Report, RouteError> {
        self.report_arcs(points, s, true).map(|(r, _)| r)
    }

    /// `report` plus the arcs of the route, in order.
    /// `fallbacks`: check ways around the biggest chokepoints (one CCH customization each).
    fn report_arcs(
        &self,
        points: &[[f64; 2]],
        s: &Settings,
        fallbacks: bool,
    ) -> Result<(Report, Vec<usize>), RouteError> {
        let ids = self.prepare(points)?;
        let m = self.metric(s);
        let (route, arcs) = self
            .query(&ids, &m.0, &m.1)
            .map_err(|e| self.why(e, &ids))?;
        let g = &self.g;
        let mut found: Vec<(usize, Chokepoint, Vec<usize>)> = Vec::new();
        for (bit, kind) in [
            (FLAG_BRIDGE, "bridge"),
            (FLAG_TUNNEL, "tunnel"),
            (FLAG_FERRY, "ferry"),
            (FLAG_BORDER, "border"),
            (FLAG_TOLL, "toll"),
        ] {
            let mut i = 0;
            while i < arcs.len() {
                if g.arc_flags[arcs[i]] & bit == 0 {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < arcs.len() && g.arc_flags[arcs[i]] & bit != 0 {
                    i += 1;
                }
                let run: Vec<usize> = arcs[start..i].to_vec();
                let len: u64 = run.iter().map(|&a| g.arc_len_m[a] as u64).sum();
                if bit == FLAG_BRIDGE && len < MIN_BRIDGE_M {
                    continue;
                }
                let first = run[0];
                let gi = g.arc_geom_first[first] as usize;
                let pick = |v: &Vec<u32>| {
                    run.iter()
                        .filter_map(|&a| v.get(a).and_then(|&i| g.names.get(i as usize)))
                        .find(|n| !n.is_empty())
                        .cloned()
                };
                let name = match (pick(&g.arc_title), pick(&g.arc_name)) {
                    (Some(t), Some(r)) if t != r => format!("{t} ({r})"),
                    (Some(t), _) => t,
                    (None, Some(r)) => r,
                    (None, None) => String::new(),
                };
                found.push((
                    start,
                    Chokepoint {
                        kind: kind.into(),
                        name,
                        lat: g.geom_lat[gi] as f64,
                        lon: g.geom_lon[gi] as f64,
                        length_m: len,
                        fallback: None,
                        fallback_checked: false,
                    },
                    run,
                ));
            }
        }
        found.sort_by_key(|(start, _, _)| *start);
        // Fallbacks for the biggest: ferries, borders, then the longest bridges and tunnels.
        let rank = |c: &Chokepoint| {
            let k = match c.kind.as_str() {
                "ferry" => 0,
                "border" => 1,
                "bridge" | "tunnel" => 2,
                _ => 3,
            };
            (k, u64::MAX - c.length_m)
        };
        let mut order: Vec<usize> = (0..found.len()).collect();
        order.sort_by_key(|&i| rank(&found[i].1));
        for &i in order.iter().take(if fallbacks { MAX_FALLBACKS } else { 0 }) {
            let mut w = m.0.clone();
            let run = &found[i].2;
            for &a in run {
                w[a] = INF_WEIGHT;
                // The same road in the other direction.
                let (u, v) = (self.tail_of(a), g.head[a]);
                for b in g.first_out[v as usize]..g.first_out[v as usize + 1] {
                    if g.head[b as usize] == u {
                        w[b as usize] = INF_WEIGHT;
                    }
                }
            }
            let metric = self.cch.customize(&w);
            found[i].1.fallback_checked = true;
            found[i].1.fallback = self.query(&ids, &w, &metric).ok().map(|(alt, _)| Fallback {
                extra_m: alt.length_m as i64 - route.length_m as i64,
                extra_s: alt.time_s as i64 - route.time_s as i64,
            });
        }
        Ok((
            Report {
                route,
                chokepoints: found.into_iter().map(|(_, c, _)| c).collect(),
            },
            arcs,
        ))
    }

    /// The route with per-stretch facts: people-km, road classes, towns entered and the
    /// settings each stretch breaks or strains.
    pub fn analyze(&self, points: &[[f64; 2]], s: &Settings) -> Result<Analysis, RouteError> {
        self.report_and_analysis(points, s).map(|(_, a)| a)
    }

    /// `report` and `analyze` from one routing.
    pub fn report_and_analysis(
        &self,
        points: &[[f64; 2]],
        s: &Settings,
    ) -> Result<(Report, Analysis), RouteError> {
        self.report_and_analysis_judged(points, s, s)
    }

    /// Routed with `s`, violations counted against `judge` (the user's settings when a
    /// proposal routes with other ones).
    pub fn report_and_analysis_judged(
        &self,
        points: &[[f64; 2]],
        s: &Settings,
        judge: &Settings,
    ) -> Result<(Report, Analysis), RouteError> {
        self.analysis_inner(points, s, judge, true)
    }

    fn analysis_inner(
        &self,
        points: &[[f64; 2]],
        s: &Settings,
        judge: &Settings,
        fallbacks: bool,
    ) -> Result<(Report, Analysis), RouteError> {
        let (report, arcs) = self.report_arcs(points, s, fallbacks)?;
        let s = judge;
        let g = &self.g;
        let point = |i: usize| [g.geom_lon[i] as f64, g.geom_lat[i] as f64];
        // Raw runs of one class: (class, length km, people-km, closeness·len, start, end).
        struct Run {
            class: u8,
            km: f64,
            pkm: f64,
            hot: f64,
            start: [f64; 2],
            end: [f64; 2],
        }
        let mut runs: Vec<Run> = Vec::new();
        let (mut km_total, mut time_ds) = (0.0, 0u64);
        for &a in &arcs {
            let km = g.arc_len_m[a] as f64 / 1000.0;
            let pkm = km * self.people[a] as f64 / 255.0;
            km_total += km;
            time_ds += self.time_ds[a] as u64;
            let (gs, ge) = (
                g.arc_geom_first[a] as usize,
                g.arc_geom_first[a + 1] as usize,
            );
            let hot = if self.people[a] as f64 / 255.0 >= PEOPLE_VIOLATION {
                km
            } else {
                0.0
            };
            let c = g.arc_class[a];
            match runs.last_mut() {
                Some(r) if r.class == c => {
                    r.km += km;
                    r.pkm += pkm;
                    r.hot += hot;
                    r.end = point(ge - 1);
                }
                _ => runs.push(Run {
                    class: c,
                    km,
                    pkm,
                    hot,
                    start: point(gs),
                    end: point(ge - 1),
                }),
            }
        }
        // Merge short runs (and then the shortest while too many) into the longer neighbour.
        let merge = |runs: &mut Vec<Run>, i: usize| {
            let j = if i == 0 {
                1
            } else if i + 1 == runs.len() || runs[i - 1].km >= runs[i + 1].km {
                i - 1
            } else {
                i + 1
            };
            let r = runs.remove(i);
            let j = if j > i { j - 1 } else { j };
            let t = &mut runs[j];
            t.km += r.km;
            t.pkm += r.pkm;
            t.hot += r.hot;
            if j < i {
                t.end = r.end;
            } else {
                t.start = r.start;
            }
        };
        while runs.len() > 1 {
            let short = runs
                .iter()
                .enumerate()
                .filter(|(_, r)| r.km < MIN_STRETCH_KM)
                .min_by(|a, b| a.1.km.total_cmp(&b.1.km))
                .map(|(i, _)| i);
            match short {
                Some(i) => merge(&mut runs, i),
                None => break,
            }
        }
        while runs.len() > MAX_STRETCHES {
            let i = runs
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.km.total_cmp(&b.1.km))
                .map(|(i, _)| i)
                .unwrap_or(0);
            merge(&mut runs, i);
        }
        let people_level = matches!(s.people, Level::Strong | Level::Forbid);
        let mut from = 0.0;
        let mut km_by_class = std::collections::BTreeMap::new();
        let stretches: Vec<Stretch> = runs
            .into_iter()
            .map(|r| {
                let class = class_name(r.class).to_string();
                *km_by_class.entry(class.clone()).or_insert(0.0) += r.km;
                let mut violates = Vec::new();
                if let Some(l) =
                    class_level(s, &class).filter(|l| matches!(l, Level::Strong | Level::Forbid))
                {
                    violates.push(format!("{class} {}", level_name(l)));
                }
                if people_level && r.hot >= PEOPLE_HOT_KM {
                    violates.push(format!("people {}", level_name(s.people)));
                }
                let st = Stretch {
                    from_km: from,
                    to_km: from + r.km,
                    class,
                    people_km: r.pkm,
                    hot_km: r.hot,
                    start: r.start,
                    end: r.end,
                    violates,
                };
                from += r.km;
                st
            })
            .collect();
        let mut chokepoints = std::collections::BTreeMap::new();
        for c in &report.chokepoints {
            *chokepoints.entry(c.kind.clone()).or_insert(0) += 1;
        }
        let totals = Totals {
            time_min: (time_ds / 10) as f64 / 60.0,
            length_km: km_total,
            people_km: stretches.iter().map(|s| s.people_km).sum(),
            km_by_class,
            chokepoints,
            violations: stretches.iter().filter(|s| !s.violates.is_empty()).count() as u32,
            violation_km: stretches.iter().map(Stretch::violating_km).sum(),
        };
        let analysis = Analysis {
            totals,
            towns: self.towns_on(&report.route.geometry),
            stretches,
            chokepoints: report.chokepoints.clone(),
        };
        Ok((report, analysis))
    }

    /// Towns (2 000+) whose inner half-zone the line enters, in order of entry.
    fn towns_on(&self, line: &[[f64; 2]]) -> Vec<TownHit> {
        use rstar::AABB;
        type Zone = GeomWithData<rstar::primitives::Rectangle<[f64; 2]>, usize>;
        let g = &self.g;
        let zones: Vec<Zone> = g
            .places
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let pop = effective_population(&p.kind, p.population);
                (pop >= TOWN_MIN_POP).then(|| {
                    let r = zone_radius_m(pop) / 2.0;
                    let dlat = r / 111_320.0;
                    let dlon = dlat / p.lat.to_radians().cos().max(0.01);
                    GeomWithData::new(
                        rstar::primitives::Rectangle::from_corners(
                            [p.lon - dlon, p.lat - dlat],
                            [p.lon + dlon, p.lat + dlat],
                        ),
                        i,
                    )
                })
            })
            .collect();
        if zones.is_empty() {
            return Vec::new();
        }
        let tree = RTree::bulk_load(zones);
        let mut hits: Vec<TownHit> = Vec::new();
        let mut index: std::collections::HashMap<usize, usize> = Default::default();
        for w in line.windows(2) {
            let d = haversine(w[0][1], w[0][0], w[1][1], w[1][0]);
            let n = (d / 100.0).ceil().max(1.0) as usize;
            for k in 0..n {
                let t = (k as f64 + 0.5) / n as f64;
                let p = [
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ];
                for z in tree.locate_in_envelope_intersecting(&AABB::from_point(p)) {
                    let pl = &g.places[z.data];
                    let pop = effective_population(&pl.kind, pl.population);
                    if haversine(pl.lat, pl.lon, p[1], p[0]) > zone_radius_m(pop) / 2.0 {
                        continue;
                    }
                    let h = *index.entry(z.data).or_insert_with(|| {
                        hits.push(TownHit {
                            name: pl.name.clone(),
                            population: pop,
                            km_inside: 0.0,
                            entry: p,
                        });
                        hits.len() - 1
                    });
                    hits[h].km_inside += d / n as f64 / 1000.0;
                }
            }
        }
        hits
    }

    /// Detour candidates: for the longest violating stretches, one via
    /// point 5 and 10 km to each side of the stretch middle, inserted where it adds the
    /// least straight-line detour. Each is routed with `s` and judged by `judge`;
    /// candidates that do not route are dropped. Empty when nothing is violated.
    pub fn alternatives(
        &self,
        points: &[[f64; 2]],
        s: &Settings,
        judge: &Settings,
        max: usize,
    ) -> Result<Vec<Candidate>, RouteError> {
        if points.len() >= MAX_POINTS {
            return Err(RouteError::TooManyForDetours);
        }
        let (_, base) = self.analysis_inner(points, s, judge, false)?;
        let mut out = Vec::new();
        for st in worst_stretches(&base.stretches, ALT_STRETCHES) {
            let mid = [
                (st.start[0] + st.end[0]) / 2.0,
                (st.start[1] + st.end[1]) / 2.0,
            ];
            let k = mid[1].to_radians().cos().max(0.01);
            let (dx, dy) = ((st.end[0] - st.start[0]) * k, st.end[1] - st.start[1]);
            let len = dx.hypot(dy);
            // Unit vector across the stretch (in "km-like" plane units); a point stretch → north.
            let (px, py) = if len > 0.0 {
                (-dy / len, dx / len)
            } else {
                (0.0, 1.0)
            };
            for km in ALT_OFFSETS_KM {
                for side in [1.0, -1.0] {
                    let d = km / 111.32;
                    let via = [mid[0] + side * px * d / k, mid[1] + side * py * d];
                    let at = (0..points.len() - 1)
                        .min_by(|&i, &j| {
                            let cost = |i: usize| {
                                flat_km(points[i], via) + flat_km(via, points[i + 1])
                                    - flat_km(points[i], points[i + 1])
                            };
                            cost(i).total_cmp(&cost(j))
                        })
                        .unwrap_or(0);
                    let mut pts = points.to_vec();
                    pts.insert(at + 1, via);
                    if let Ok((_, analysis)) = self.analysis_inner(&pts, s, judge, false) {
                        let dir = if (side * py).abs() >= (side * px).abs() {
                            if side * py > 0.0 {
                                "north"
                            } else {
                                "south"
                            }
                        } else if side * px > 0.0 {
                            "east"
                        } else {
                            "west"
                        };
                        out.push(Candidate {
                            label: format!(
                                "{km:.0} km {dir} of km {:.0}–{:.0} ({})",
                                st.from_km,
                                st.to_km,
                                st.violates.join(", ")
                            ),
                            points: pts,
                            analysis,
                        });
                        if out.len() >= max {
                            return Ok(out);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Printable route sheet: legs by road, places along the route, chokepoints.
    pub fn sheet(&self, points: &[[f64; 2]], s: &Settings) -> Result<Sheet, RouteError> {
        use rstar::AABB;
        let ids = self.prepare(points)?;
        let m = self.metric(s);
        let (route, arcs) = self
            .query(&ids, &m.0, &m.1)
            .map_err(|e| self.why(e, &ids))?;
        let g = &self.g;
        // Legs: consecutive arcs with the same road name.
        let mut legs: Vec<Leg> = Vec::new();
        let mut km = 0.0;
        let mut i = 0;
        while i < arcs.len() {
            let name = g.arc_name.get(arcs[i]).copied().unwrap_or(0);
            let start = i;
            while i < arcs.len() && g.arc_name.get(arcs[i]).copied().unwrap_or(0) == name {
                i += 1;
            }
            let first = g.arc_geom_first[arcs[start]] as usize;
            let last = g.arc_geom_first[arcs[i - 1] + 1] as usize - 1;
            let length: u64 = arcs[start..i].iter().map(|&a| g.arc_len_m[a] as u64).sum();
            let time: u64 = arcs[start..i]
                .iter()
                .map(|&a| self.time_ds[a] as u64)
                .sum::<u64>()
                / 10;
            legs.push(Leg {
                road: g.names.get(name as usize).cloned().unwrap_or_default(),
                start_km: km,
                length_m: length,
                bearing: crate::geo::bearing(
                    g.geom_lat[first] as f64,
                    g.geom_lon[first] as f64,
                    g.geom_lat[last] as f64,
                    g.geom_lon[last] as f64,
                ),
                time_s: time,
                start: [g.geom_lon[first] as f64, g.geom_lat[first] as f64],
            });
            km += length as f64 / 1000.0;
        }
        // Places near the route: nearest approach and the distance along the route there.
        let zones: Vec<GeomWithData<[f64; 2], usize>> = g
            .places
            .iter()
            .enumerate()
            .map(|(i, p)| GeomWithData::new([p.lon, p.lat], i))
            .collect();
        let tree = RTree::bulk_load(zones);
        let mut best: std::collections::HashMap<usize, (f64, f64)> = Default::default();
        let mut along = 0.0;
        let mut prev: Option<[f64; 2]> = None;
        let dlat = SHEET_PLACE_M / 111_320.0;
        for p in &route.geometry {
            if let Some(q) = prev {
                along += haversine(q[1], q[0], p[1], p[0]);
            }
            prev = Some(*p);
            let dlon = dlat / p[1].to_radians().cos().max(0.01);
            let env = AABB::from_corners([p[0] - dlon, p[1] - dlat], [p[0] + dlon, p[1] + dlat]);
            for z in tree
                .locate_in_envelope(&env)
                .filter(|z| matches!(g.places[z.data].kind.as_str(), "city" | "town" | "village"))
            {
                let d = haversine(p[1], p[0], z.geom()[1], z.geom()[0]);
                if d <= SHEET_PLACE_M {
                    let e = best.entry(z.data).or_insert((f64::MAX, 0.0));
                    if d < e.0 {
                        *e = (d, along / 1000.0);
                    }
                }
            }
        }
        let mut places: Vec<PlaceOnRoute> = best
            .into_iter()
            .map(|(i, (d, at))| {
                let p = &g.places[i];
                PlaceOnRoute {
                    name: p.name.clone(),
                    population: p.population,
                    kind: p.kind.clone(),
                    at_km: at,
                    off_m: d.round() as u64,
                }
            })
            .collect();
        places.sort_by(|a, b| a.at_km.total_cmp(&b.at_km));
        let chokepoints = self.report(points, s)?.chokepoints;
        Ok(Sheet {
            route,
            legs,
            places,
            chokepoints,
        })
    }

    /// Zones around populated places whose centre is in `bbox` (`[w, s, e, n]`), largest
    /// population first, at most `limit`.
    pub fn people_in(&self, bbox: [f64; 4], limit: usize) -> Vec<PeopleZone> {
        let [w, s, e, n] = bbox;
        let mut v: Vec<PeopleZone> = self
            .g
            .places
            .iter()
            .filter(|p| p.lon >= w && p.lon <= e && p.lat >= s && p.lat <= n)
            .map(|p| (p, effective_population(&p.kind, p.population)))
            .filter(|(_, pop)| *pop > 0)
            .map(|(p, pop)| PeopleZone {
                lon: p.lon,
                lat: p.lat,
                radius_m: zone_radius_m(pop),
                name: p.name.clone(),
                population: pop,
            })
            .collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.population));
        v.truncate(limit);
        v
    }

    /// Places by name (any of their names), folded: exact, then prefix, then contains;
    /// bigger places first within a class.
    pub fn find_place(&self, q: &str, limit: usize) -> Vec<PlaceHit> {
        let q = crate::geo::fold(q);
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, u64, &crate::graph::Place)> = self
            .g
            .places
            .iter()
            .filter_map(|p| {
                let class = std::iter::once(&p.name)
                    .chain(p.names.iter())
                    .map(|n| {
                        let f = crate::geo::fold(n);
                        if f == q {
                            0
                        } else if f.starts_with(&q) {
                            1
                        } else if f.contains(&q) {
                            2
                        } else {
                            3
                        }
                    })
                    .min()
                    .unwrap_or(3);
                (class < 3).then_some((class, p.population, p))
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        hits.into_iter()
            .take(limit)
            .map(|(_, _, p)| PlaceHit {
                name: p.name.clone(),
                kind: p.kind.clone(),
                population: p.population,
                lat: p.lat,
                lon: p.lon,
            })
            .collect()
    }

    fn tail_of(&self, a: usize) -> u32 {
        // first_out is sorted: the tail is the last node whose first arc is ≤ a.
        (self.g.first_out.partition_point(|&f| f as usize <= a) - 1) as u32
    }
}
