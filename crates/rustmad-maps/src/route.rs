//! Routing on the road graph with CCH: per-request settings become arc weights (travel
//! time × factors); a customized metric per settings set is cached.

use crate::graph::{
    haversine, RoadGraph, CLASS_MOTORWAY, CLASS_PRIMARY, CLASS_TRUNK, FLAG_BRIDGE, FLAG_FERRY,
    FLAG_TRACK, FLAG_TUNNEL,
};
use cch::{Cch, Metric, INF_WEIGHT};
use rstar::{primitives::GeomWithData, RTree};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// A point farther than this from every road node is refused.
pub const MAX_SNAP_M: f64 = 5_000.0;
/// Most points in one request (each leg is a CCH query).
pub const MAX_POINTS: usize = 25;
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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RouteError {
    #[error("no road near point {0}")]
    NoRoadNear(usize),
    #[error("no route")]
    NoRoute,
    #[error("routing is not ready")]
    NotReady,
    #[error("at least two points are needed")]
    TooFewPoints,
    #[error("at most 25 points")]
    TooManyPoints,
    #[error("a route point is inside the blockage \"{0}\"")]
    Blocked(String),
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
        let r = Router {
            nodes: RTree::bulk_load(pts),
            main,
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
                for l in levels {
                    match l.factor() {
                        Some(x) => f *= x,
                        None => return INF_WEIGHT,
                    }
                }
                if blocked.get(a).copied().unwrap_or(false) {
                    return INF_WEIGHT;
                }
                self.time_ds[a].saturating_mul(f).min(INF_WEIGHT - 1)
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

    /// Route through `points` (`[lon, lat]`) in order.
    pub fn route(&self, points: &[[f64; 2]], s: &Settings) -> Result<Route, RouteError> {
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
        let ids = points
            .iter()
            .enumerate()
            .map(|(i, p)| self.snap(*p).ok_or(RouteError::NoRoadNear(i)))
            .collect::<Result<Vec<u32>, _>>()?;
        let m = self.metric(s);
        let (w, metric) = (&m.0, &m.1);
        let g = &self.g;
        let mut out = Route {
            geometry: Vec::new(),
            length_m: 0,
            time_s: 0,
            bridges: 0,
            tunnels: 0,
            ferries: 0,
        };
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
        Ok(out)
    }
}
