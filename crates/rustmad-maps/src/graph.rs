//! Road graph for routing (car profile), built from OSM elements in two passes.
//!
//! Chains are compressed: graph nodes are way ends, junctions (a node used by two or more
//! ways) and cut points (next to a node without coordinates). Each arc keeps its geometry,
//! length, class, flags and default speed. Arrays are in CSR form for `cch`.

use std::collections::{HashMap, HashSet};

/// An OSM element as the builder sees it (the PBF adapter or tests produce them).
#[derive(Debug, Clone)]
pub enum Elem {
    Node {
        id: i64,
        lat: f64,
        lon: f64,
        tags: Vec<(String, String)>,
    },
    Way {
        id: i64,
        refs: Vec<i64>,
        tags: Vec<(String, String)>,
    },
}

pub const CLASS_MOTORWAY: u8 = 0;
pub const CLASS_TRUNK: u8 = 1;
pub const CLASS_PRIMARY: u8 = 2;
pub const CLASS_SECONDARY: u8 = 3;
pub const CLASS_TERTIARY: u8 = 4;
pub const CLASS_MINOR: u8 = 5;
pub const CLASS_SERVICE: u8 = 6;
pub const CLASS_TRACK: u8 = 7;
pub const CLASS_FERRY: u8 = 8;

pub const FLAG_BRIDGE: u8 = 1;
pub const FLAG_TUNNEL: u8 = 2;
pub const FLAG_FERRY: u8 = 4;
pub const FLAG_TRACK: u8 = 8;
pub const FLAG_BORDER: u8 = 16;
pub const FLAG_TOLL: u8 = 32;

/// A populated place (`place` + `population` + `name`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Place {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
    pub population: u64,
    pub kind: String,
    /// Other names (`name:ru`, `name:en`, …) for search.
    #[serde(default)]
    pub names: Vec<String>,
}

/// `place` values kept as named places (population optional).
pub const PLACE_KINDS: [&str; 5] = ["city", "town", "village", "hamlet", "suburb"];

/// `767 131`, `12,500`, `3000;3100` → the first number.
fn population(v: &str) -> Option<u64> {
    let mut n: u64 = 0;
    let mut any = false;
    for c in v.trim().chars() {
        match c {
            '0'..='9' => {
                n = n.checked_mul(10)?.checked_add(c as u64 - '0' as u64)?;
                any = true;
            }
            ' ' | ',' | '.' | '\u{a0}' | '\'' => {}
            _ => break,
        }
    }
    (any && n > 0).then_some(n)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoadGraph {
    pub node_lat: Vec<f32>,
    pub node_lon: Vec<f32>,
    /// CSR: arcs of node `n` are `first_out[n]..first_out[n + 1]`.
    pub first_out: Vec<u32>,
    pub head: Vec<u32>,
    pub arc_len_m: Vec<u32>,
    pub arc_class: Vec<u8>,
    pub arc_flags: Vec<u8>,
    /// km/h.
    pub arc_speed: Vec<u8>,
    /// Geometry of arc `a` is `arc_geom_first[a]..arc_geom_first[a + 1]` in `geom_*`.
    pub arc_geom_first: Vec<u32>,
    pub geom_lat: Vec<f32>,
    pub geom_lon: Vec<f32>,
    /// Index into `names` per arc (0 — no name).
    pub arc_name: Vec<u32>,
    /// Own name of the way (`name` tag: a bridge, a tunnel), index into `names`.
    pub arc_title: Vec<u32>,
    pub names: Vec<String>,
    pub places: Vec<Place>,
}

impl RoadGraph {
    pub fn node_count(&self) -> usize {
        self.node_lat.len()
    }

    /// Tail node of every arc (CSR expanded).
    pub fn tails(&self) -> Vec<u32> {
        let mut t = Vec::with_capacity(self.head.len());
        for n in 0..self.node_count() {
            let k = (self.first_out[n + 1] - self.first_out[n]) as usize;
            t.extend(std::iter::repeat_n(n as u32, k));
        }
        t
    }
}

/// A car road from pass 1; its nodes are `refs[start..end]` of the build's flat list.
struct Road {
    start: usize,
    end: usize,
    name: u32,
    title: u32,
    class: u8,
    flags: u8,
    speed: u8,
    /// 0 both ways, 1 forward only, -1 backward only.
    dir: i8,
}

fn tag<'a>(tags: &'a [(String, String)], k: &str) -> Option<&'a str> {
    tags.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

fn yes(v: Option<&str>) -> bool {
    matches!(v, Some(v) if v != "no" && v != "0" && v != "false")
}

/// Car-routable road from way tags; none if cars may not use it. Range and names: the caller.
fn road(tags: &[(String, String)]) -> Option<Road> {
    let hw = tag(tags, "highway");
    let ferry = tag(tags, "route") == Some("ferry");
    let (class, base, link) = match hw.unwrap_or("") {
        "motorway" => (CLASS_MOTORWAY, 110, false),
        "motorway_link" => (CLASS_MOTORWAY, 110, true),
        "trunk" => (CLASS_TRUNK, 90, false),
        "trunk_link" => (CLASS_TRUNK, 90, true),
        "primary" => (CLASS_PRIMARY, 70, false),
        "primary_link" => (CLASS_PRIMARY, 70, true),
        "secondary" => (CLASS_SECONDARY, 60, false),
        "secondary_link" => (CLASS_SECONDARY, 60, true),
        "tertiary" => (CLASS_TERTIARY, 50, false),
        "tertiary_link" => (CLASS_TERTIARY, 50, true),
        "unclassified" | "residential" | "road" => (CLASS_MINOR, 40, false),
        "living_street" | "service" => (CLASS_SERVICE, 20, false),
        "track" => (CLASS_TRACK, 15, false),
        _ if ferry => (CLASS_FERRY, 20, false),
        _ => return None,
    };
    let denied = |k: &str| matches!(tag(tags, k), Some("no" | "private"));
    let allowed = |k: &str| {
        matches!(
            tag(tags, k),
            Some("yes" | "designated" | "permissive" | "destination")
        )
    };
    let cars_ok = allowed("motor_vehicle") || allowed("motorcar");
    if !cars_ok
        && (denied("access") || denied("motor_vehicle") || denied("motorcar") || denied("vehicle"))
    {
        return None;
    }
    let mut speed = if link { base - 20 } else { base };
    if let Some(ms) = tag(tags, "maxspeed").and_then(|v| v.trim().parse::<u32>().ok()) {
        speed = ms.clamp(5, 130) as u8;
    }
    let mut flags = 0;
    if yes(tag(tags, "bridge")) {
        flags |= FLAG_BRIDGE;
    }
    if yes(tag(tags, "tunnel")) {
        flags |= FLAG_TUNNEL;
    }
    if ferry {
        flags |= FLAG_FERRY;
    }
    if class == CLASS_TRACK {
        flags |= FLAG_TRACK;
    }
    let dir = match tag(tags, "oneway") {
        Some("yes" | "1" | "true") => 1,
        Some("-1" | "reverse") => -1,
        Some("no" | "0" | "false") => 0,
        _ if matches!(tag(tags, "junction"), Some("roundabout" | "circular")) => 1,
        _ if hw == Some("motorway") => 1,
        _ => 0,
    };
    Some(Road {
        start: 0,
        end: 0,
        name: 0,
        title: 0,
        class,
        flags,
        speed,
        dir,
    })
}

/// Great-circle distance in metres.
pub fn haversine(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    6_371_000.0 * 2.0 * h.sqrt().asin()
}

/// An arc before the CSR: its geometry is `rix[gs..=ge]` (reversed when `rev`).
struct Arc {
    name: u32,
    title: u32,
    tail: u32,
    head: u32,
    len: u32,
    gs: u32,
    ge: u32,
    class: u8,
    flags: u8,
    speed: u8,
    rev: bool,
}

/// Two passes: `ways` yields the ways, `nodes` yields the nodes (may repeat across
/// extracts). `progress` gets 0…1.
///
/// Memory: dense arrays, no hash map per node. Road nodes are a sorted id table; roads
/// and arcs refer to it by `u32` index; arc geometry is a range of those indices.
pub fn build(
    mut ways: impl FnMut(&mut dyn FnMut(Elem)),
    mut nodes: impl FnMut(&mut dyn FnMut(Elem)),
    progress: &dyn Fn(f32),
) -> RoadGraph {
    // Pass 1: car roads only; their node ids go into one flat list.
    let mut seen = HashSet::new();
    let mut roads: Vec<Road> = Vec::new();
    let mut refs: Vec<i64> = Vec::new();
    let mut names: Vec<String> = vec![String::new()];
    let mut name_ix: HashMap<String, u32> = HashMap::new();
    ways(&mut |e| {
        if let Elem::Way { id, refs: wr, tags } = e {
            if wr.len() < 2 {
                return;
            }
            let Some(mut r) = road(&tags) else {
                return;
            };
            if !seen.insert(id) {
                return;
            }
            // Major roads go by their number (A1), not by the name of a bridge or tunnel.
            let major = matches!(
                tag(&tags, "highway"),
                Some(
                    "motorway"
                        | "motorway_link"
                        | "trunk"
                        | "trunk_link"
                        | "primary"
                        | "primary_link"
                )
            );
            let label = if major {
                tag(&tags, "ref").or_else(|| tag(&tags, "name"))
            } else {
                tag(&tags, "name").or_else(|| tag(&tags, "ref"))
            }
            .unwrap_or("");
            let mut intern = |label: &str| -> u32 {
                if label.is_empty() {
                    return 0;
                }
                *name_ix
                    .entry(label.replace('\n', " "))
                    .or_insert_with_key(|k| {
                        names.push(k.clone());
                        (names.len() - 1) as u32
                    })
            };
            r.name = intern(label);
            r.title = intern(tag(&tags, "name").unwrap_or(""));
            r.start = refs.len();
            refs.extend_from_slice(&wr);
            r.end = refs.len();
            roads.push(r);
        }
    });
    drop(seen);
    drop(name_ix);
    progress(0.4);
    // Node table: sorted unique ids; use counts (way ends count twice: always nodes).
    let mut ids = refs.clone();
    ids.sort_unstable();
    ids.dedup();
    ids.shrink_to_fit();
    assert!(
        ids.len() < u32::MAX as usize && refs.len() < u32::MAX as usize,
        "road graph: too many nodes for u32 indices"
    );
    let mut uses = vec![0u8; ids.len()];
    let mut rix: Vec<u32> = Vec::with_capacity(refs.len());
    for r in &roads {
        let last = r.end - r.start - 1;
        for (k, n) in refs[r.start..r.end].iter().enumerate() {
            let i = ids.binary_search(n).expect("road node in the table");
            uses[i] = uses[i].saturating_add(if k == 0 || k == last { 2 } else { 1 });
            rix.push(i as u32);
        }
    }
    drop(refs);
    // Pass 2: coordinates of the nodes the roads use (the first copy wins).
    let mut lat = vec![f32::NAN; ids.len()];
    let mut lon = vec![f32::NAN; ids.len()];
    let mut barrier: HashMap<u32, u8> = HashMap::new();
    let mut places: Vec<Place> = Vec::new();
    let mut place_ids = HashSet::new();
    nodes(&mut |e| {
        if let Elem::Node {
            id,
            lat: la,
            lon: lo,
            tags,
        } = e
        {
            if let Ok(i) = ids.binary_search(&id) {
                if lat[i].is_nan() {
                    lat[i] = la as f32;
                    lon[i] = lo as f32;
                }
                match tag(&tags, "barrier") {
                    Some("border_control") => {
                        barrier.insert(i as u32, FLAG_BORDER);
                    }
                    Some("toll_booth") => {
                        barrier.insert(i as u32, FLAG_TOLL);
                    }
                    _ => {}
                }
            }
            if let (Some(kind), Some(name)) = (tag(&tags, "place"), tag(&tags, "name")) {
                if PLACE_KINDS.contains(&kind) && place_ids.insert(id) {
                    let names = ["name:ru", "name:en", "name:pl", "name:de", "int_name"]
                        .iter()
                        .filter_map(|k| tag(&tags, k))
                        .filter(|n| *n != name)
                        .map(str::to_string)
                        .collect();
                    places.push(Place {
                        lat: la,
                        lon: lo,
                        name: name.to_string(),
                        population: tag(&tags, "population").and_then(population).unwrap_or(0),
                        kind: kind.to_string(),
                        names,
                    });
                }
            }
        }
    });
    drop(ids);
    drop(place_ids);
    progress(0.7);
    // Split roads at graph nodes; a node without coordinates cuts the road.
    let has = |i: u32| !lat[i as usize].is_nan();
    let mut node_of = vec![u32::MAX; lat.len()];
    let mut node_lat = Vec::new();
    let mut node_lon = Vec::new();
    let mut id_of = |i: u32| -> u32 {
        let slot = &mut node_of[i as usize];
        if *slot == u32::MAX {
            node_lat.push(lat[i as usize]);
            node_lon.push(lon[i as usize]);
            *slot = (node_lat.len() - 1) as u32;
        }
        *slot
    };
    let mut arcs: Vec<Arc> = Vec::new();
    for r in &roads {
        let seg = &rix[r.start..r.end];
        let mut start: Option<usize> = None;
        for i in 0..seg.len() {
            if !has(seg[i]) {
                start = None;
                continue;
            }
            let Some(s) = start else {
                start = Some(i);
                continue;
            };
            let next_missing = seg.get(i + 1).is_none_or(|n| !has(*n));
            let junction = uses[seg[i] as usize] >= 2;
            if !(junction || next_missing) {
                continue;
            }
            let len = seg[s..=i]
                .windows(2)
                .map(|w| {
                    let (a, b) = (w[0] as usize, w[1] as usize);
                    haversine(lat[a] as f64, lon[a] as f64, lat[b] as f64, lon[b] as f64)
                })
                .sum::<f64>()
                .round()
                .max(1.0) as u32;
            let flags = seg[s..i]
                .iter()
                .fold(r.flags, |f, n| f | barrier.get(n).copied().unwrap_or(0));
            let a = id_of(seg[s]);
            let b = id_of(seg[i]);
            start = Some(i);
            if a == b {
                continue;
            }
            let (gs, ge) = ((r.start + s) as u32, (r.start + i) as u32);
            let arc = |tail, head, rev| Arc {
                name: r.name,
                title: r.title,
                tail,
                head,
                len,
                gs,
                ge,
                class: r.class,
                flags,
                speed: r.speed,
                rev,
            };
            if r.dir >= 0 {
                arcs.push(arc(a, b, false));
            }
            if r.dir <= 0 {
                arcs.push(arc(b, a, true));
            }
        }
    }
    drop(roads);
    drop(uses);
    drop(barrier);
    drop(node_of);
    arcs.sort_by_key(|a| a.tail);
    let n = node_lat.len();
    let m = arcs.len();
    let geom: usize = arcs.iter().map(|a| (a.ge - a.gs + 1) as usize).sum();
    let mut g = RoadGraph {
        node_lat,
        node_lon,
        first_out: vec![0; n + 1],
        head: Vec::with_capacity(m),
        arc_len_m: Vec::with_capacity(m),
        arc_class: Vec::with_capacity(m),
        arc_flags: Vec::with_capacity(m),
        arc_speed: Vec::with_capacity(m),
        arc_geom_first: Vec::with_capacity(m + 1),
        geom_lat: Vec::with_capacity(geom),
        geom_lon: Vec::with_capacity(geom),
        arc_name: Vec::with_capacity(m),
        arc_title: Vec::with_capacity(m),
        names,
        places,
    };
    g.arc_geom_first.push(0);
    for a in arcs {
        g.first_out[a.tail as usize + 1] += 1;
        g.head.push(a.head);
        g.arc_len_m.push(a.len);
        g.arc_class.push(a.class);
        g.arc_flags.push(a.flags);
        g.arc_speed.push(a.speed);
        g.arc_name.push(a.name);
        g.arc_title.push(a.title);
        let span = &rix[a.gs as usize..=a.ge as usize];
        let mut push = |i: &u32| {
            g.geom_lat.push(lat[*i as usize]);
            g.geom_lon.push(lon[*i as usize]);
        };
        if a.rev {
            span.iter().rev().for_each(&mut push);
        } else {
            span.iter().for_each(&mut push);
        }
        g.arc_geom_first.push(g.geom_lat.len() as u32);
    }
    for i in 0..n {
        g.first_out[i + 1] += g.first_out[i];
    }
    progress(1.0);
    g
}

// --- Storage: `<dir>/graph/` — `graph.json` (format version, sizes) and little-endian arrays.

pub const FORMAT_VERSION: u32 = 2;

#[derive(serde::Serialize, serde::Deserialize)]
struct Meta {
    version: u32,
    nodes: usize,
    arcs: usize,
    geom: usize,
}

fn put<T: Copy>(
    dir: &std::path::Path,
    name: &str,
    v: &[T],
    to: fn(T) -> Vec<u8>,
) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(dir.join(name))?);
    for x in v {
        f.write_all(&to(*x))?;
    }
    f.flush()
}

fn get<T>(
    dir: &std::path::Path,
    name: &str,
    n: usize,
    size: usize,
    from: fn(&[u8]) -> T,
) -> std::io::Result<Vec<T>> {
    let raw = std::fs::read(dir.join(name))?;
    if raw.len() != n * size {
        return Err(std::io::Error::other(format!(
            "{name}: {} bytes, want {}",
            raw.len(),
            n * size
        )));
    }
    Ok(raw.chunks_exact(size).map(from).collect())
}

fn f32s(b: &[u8]) -> f32 {
    f32::from_le_bytes(b.try_into().unwrap())
}
fn u32s(b: &[u8]) -> u32 {
    u32::from_le_bytes(b.try_into().unwrap())
}

/// Write the graph and its contraction order into `<dir>/graph` (via `graph.new`, then swap).
pub fn save(g: &RoadGraph, order: &[u32], dir: &std::path::Path) -> std::io::Result<()> {
    let tmp = dir.join("graph.new");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let f = |x: f32| x.to_le_bytes().to_vec();
    let u = |x: u32| x.to_le_bytes().to_vec();
    let b = |x: u8| vec![x];
    put(&tmp, "node_lat.bin", &g.node_lat, f)?;
    put(&tmp, "node_lon.bin", &g.node_lon, f)?;
    put(&tmp, "first_out.bin", &g.first_out, u)?;
    put(&tmp, "head.bin", &g.head, u)?;
    put(&tmp, "arc_len.bin", &g.arc_len_m, u)?;
    put(&tmp, "arc_class.bin", &g.arc_class, b)?;
    put(&tmp, "arc_flags.bin", &g.arc_flags, b)?;
    put(&tmp, "arc_speed.bin", &g.arc_speed, b)?;
    put(&tmp, "arc_geom_first.bin", &g.arc_geom_first, u)?;
    put(&tmp, "geom_lat.bin", &g.geom_lat, f)?;
    put(&tmp, "geom_lon.bin", &g.geom_lon, f)?;
    put(&tmp, "order.bin", order, u)?;
    put(&tmp, "arc_name.bin", &g.arc_name, u)?;
    put(&tmp, "arc_title.bin", &g.arc_title, u)?;
    std::fs::write(tmp.join("names.txt"), g.names.join("\n"))?;
    std::fs::write(
        tmp.join("places.json"),
        serde_json::to_vec(&g.places).map_err(std::io::Error::other)?,
    )?;
    let meta = Meta {
        version: FORMAT_VERSION,
        nodes: g.node_count(),
        arcs: g.head.len(),
        geom: g.geom_lat.len(),
    };
    std::fs::write(
        tmp.join("graph.json"),
        serde_json::to_vec(&meta).map_err(std::io::Error::other)?,
    )?;
    let live = dir.join("graph");
    let old = dir.join("graph.old");
    let _ = std::fs::remove_dir_all(&old);
    if live.exists() {
        std::fs::rename(&live, &old)?;
    }
    std::fs::rename(&tmp, &live)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Read `<dir>/graph`; any missing, old or broken file is an error ("routing not ready").
pub fn load(dir: &std::path::Path) -> std::io::Result<(RoadGraph, Vec<u32>)> {
    let d = dir.join("graph");
    let meta: Meta = serde_json::from_slice(&std::fs::read(d.join("graph.json"))?)
        .map_err(std::io::Error::other)?;
    if meta.version != FORMAT_VERSION {
        return Err(std::io::Error::other(format!(
            "graph format {} — rebuild the routing layer (want {FORMAT_VERSION})",
            meta.version
        )));
    }
    let (n, a, m) = (meta.nodes, meta.arcs, meta.geom);
    let g = RoadGraph {
        node_lat: get(&d, "node_lat.bin", n, 4, f32s)?,
        node_lon: get(&d, "node_lon.bin", n, 4, f32s)?,
        first_out: get(&d, "first_out.bin", n + 1, 4, u32s)?,
        head: get(&d, "head.bin", a, 4, u32s)?,
        arc_len_m: get(&d, "arc_len.bin", a, 4, u32s)?,
        arc_class: get(&d, "arc_class.bin", a, 1, |b| b[0])?,
        arc_flags: get(&d, "arc_flags.bin", a, 1, |b| b[0])?,
        arc_speed: get(&d, "arc_speed.bin", a, 1, |b| b[0])?,
        arc_geom_first: get(&d, "arc_geom_first.bin", a + 1, 4, u32s)?,
        geom_lat: get(&d, "geom_lat.bin", m, 4, f32s)?,
        geom_lon: get(&d, "geom_lon.bin", m, 4, f32s)?,
        arc_name: get(&d, "arc_name.bin", a, 4, u32s)?,
        arc_title: get(&d, "arc_title.bin", a, 4, u32s)?,
        names: std::fs::read_to_string(d.join("names.txt"))?
            .split('\n')
            .map(str::to_string)
            .collect(),
        places: serde_json::from_slice(&std::fs::read(d.join("places.json"))?)
            .map_err(std::io::Error::other)?,
    };
    let order = get(&d, "order.bin", n, 4, u32s)?;
    if g.head.iter().any(|&h| h as usize >= n)
        || g.first_out.last().copied() != Some(a as u32)
        || g.arc_name.iter().any(|&i| i as usize >= g.names.len())
        || g.arc_title.iter().any(|&i| i as usize >= g.names.len())
    {
        return Err(std::io::Error::other("graph arrays do not match"));
    }
    Ok((g, order))
}
