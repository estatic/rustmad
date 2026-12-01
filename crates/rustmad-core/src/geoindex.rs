//! Geo index of library articles: coordinates from the ZIM article HTML.
//!
//! Sources: the `geo` microformat (`<span class="geo">lat; lon</span>`, Wikipedia
//! coordinate templates) or a geohack link (`…geohack.php?params=45_48_47_N_15_58_39_E…`).

/// Article coordinates (lat, lon) from its HTML; none if absent or out of range.
pub fn coords(html: &str) -> Option<(f64, f64)> {
    geo_span(html)
        .or_else(|| geohack(html))
        .filter(|(lat, lon)| (-90.0..=90.0).contains(lat) && (-180.0..=180.0).contains(lon))
}

fn geo_span(html: &str) -> Option<(f64, f64)> {
    let at = html.find(r#"class="geo""#)?;
    let rest = &html[at..];
    let start = rest.find('>')? + 1;
    let end = rest[start..].find('<')? + start;
    let mut parts = rest[start..end].split(';');
    let lat = parts.next()?.trim().parse().ok()?;
    let lon = parts.next()?.trim().parse().ok()?;
    Some((lat, lon))
}

fn geohack(html: &str) -> Option<(f64, f64)> {
    let at = html.find("geohack")?;
    let p = html[at..].find("params=")? + at + "params=".len();
    let end = html[p..]
        .find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace())
        .map_or(html.len(), |e| p + e);
    let toks: Vec<&str> = html[p..end].split('_').collect();
    let mut i = 0;
    let mut read = |hemi: [&str; 2]| -> Option<f64> {
        let mut parts = Vec::new();
        while i < toks.len() && !hemi.contains(&toks[i]) {
            parts.push(toks[i].parse::<f64>().ok()?);
            i += 1;
        }
        let sign = match toks.get(i) {
            Some(h) if *h == hemi[1] => -1.0,
            Some(_) => 1.0,
            None => return None,
        };
        i += 1;
        let v = match parts.as_slice() {
            [d] => *d,
            [d, m] => d + m / 60.0,
            [d, m, s] => d + m / 60.0 + s / 3600.0,
            _ => return None,
        };
        Some(sign * v)
    };
    let lat = read(["N", "S"])?;
    let lon = read(["E", "W"])?;
    Some((lat, lon))
}

use rstar::{primitives::GeomWithData, RTree, AABB};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::RwLock;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Line {
    lat: f64,
    lon: f64,
    path: String,
    title: String,
}

#[derive(Debug, Clone)]
struct Item {
    book: String,
    path: String,
    title: String,
    lat: f64,
    lon: f64,
}

/// An article near a point or a line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GeoHit {
    pub book: String,
    pub path: String,
    pub title: String,
    pub lat: f64,
    pub lon: f64,
    pub dist_m: u64,
    /// Distance along the line (for `along`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_km: Option<f64>,
}

/// Great-circle distance in metres.
pub fn haversine(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let h = ((p2 - p1) / 2.0).sin().powi(2)
        + p1.cos() * p2.cos() * ((lon2 - lon1).to_radians() / 2.0).sin().powi(2);
    6_371_000.0 * 2.0 * h.sqrt().asin()
}

/// Scan a ZIM, write `out` (JSON lines: lat, lon, path, title) for articles with
/// coordinates. `progress(done, total)`. Returns the number of articles written.
pub fn build_book(
    zim: &Path,
    out: &Path,
    progress: &dyn Fn(usize, usize),
) -> Result<usize, String> {
    use std::io::Write;
    let r = crate::zim_reader::ZimReader::open(zim).map_err(|e| e.to_string())?;
    let ids = r.article_ids().map_err(|e| e.to_string())?;
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = out.with_extension("jsonl.tmp");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp).map_err(|e| e.to_string())?);
    let mut n = 0;
    let total = ids.len();
    for (i, id) in ids.into_iter().enumerate() {
        if i % 1000 == 0 {
            progress(i, total);
        }
        let Ok((title, path, html)) = r.article_html(id) else {
            continue;
        };
        if let Some((lat, lon)) = coords(&html) {
            let line = serde_json::to_string(&Line {
                lat,
                lon,
                path,
                title,
            })
            .map_err(|e| e.to_string())?;
            writeln!(f, "{line}").map_err(|e| e.to_string())?;
            n += 1;
        }
    }
    f.flush().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    progress(total, total);
    Ok(n)
}

/// All `<dir>/geo/*.jsonl` in memory with an R-tree (loaded on demand, reloadable).
#[derive(Default)]
pub struct GeoIndex {
    items: Vec<Item>,
    tree: RTree<GeomWithData<[f64; 2], usize>>,
}

impl GeoIndex {
    /// Load `<dir>/geo/*.jsonl`; broken lines are skipped.
    pub fn load(dir: &Path) -> GeoIndex {
        let mut items = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir.join("geo")) {
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for p in files
                .into_iter()
                .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            {
                let book = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                for l in text.lines() {
                    if let Ok(x) = serde_json::from_str::<Line>(l) {
                        items.push(Item {
                            book: book.clone(),
                            path: x.path,
                            title: x.title,
                            lat: x.lat,
                            lon: x.lon,
                        });
                    }
                }
            }
        }
        let tree = RTree::bulk_load(
            items
                .iter()
                .enumerate()
                .map(|(i, it)| GeomWithData::new([it.lon, it.lat], i))
                .collect(),
        );
        GeoIndex { items, tree }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn hit(&self, i: usize, dist: f64, at_km: Option<f64>) -> GeoHit {
        let it = &self.items[i];
        GeoHit {
            book: it.book.clone(),
            path: it.path.clone(),
            title: it.title.clone(),
            lat: it.lat,
            lon: it.lon,
            dist_m: dist.round() as u64,
            at_km,
        }
    }

    /// Articles within `radius_m` of a point, nearest first.
    pub fn near(&self, lat: f64, lon: f64, radius_m: f64, limit: usize) -> Vec<GeoHit> {
        self.tree
            .nearest_neighbor_iter(&[lon, lat])
            .map(|p| (p.data, haversine(lat, lon, p.geom()[1], p.geom()[0])))
            .take_while(|(_, d)| *d <= radius_m)
            .take(limit)
            .map(|(i, d)| self.hit(i, d, None))
            .collect()
    }

    /// Articles within `radius_m` of a line (`[lon, lat]` points), in line order.
    pub fn along(&self, line: &[[f64; 2]], radius_m: f64, limit: usize) -> Vec<GeoHit> {
        let mut best: std::collections::HashMap<usize, (f64, f64)> = Default::default();
        let dlat = radius_m / 111_320.0;
        let mut along = 0.0;
        let mut prev: Option<[f64; 2]> = None;
        // Densify long segments so no article between two far points is missed.
        let mut pts: Vec<([f64; 2], f64)> = Vec::new();
        for p in line {
            if let Some(q) = prev {
                let seg = haversine(q[1], q[0], p[1], p[0]);
                let steps = (seg / (radius_m.max(100.0) / 2.0)).ceil().max(1.0) as usize;
                for k in 1..=steps {
                    let t = k as f64 / steps as f64;
                    pts.push((
                        [q[0] + (p[0] - q[0]) * t, q[1] + (p[1] - q[1]) * t],
                        along + seg * t,
                    ));
                }
                along += seg;
            } else {
                pts.push((*p, 0.0));
            }
            prev = Some(*p);
        }
        for (p, at) in pts {
            let dlon = dlat / p[1].to_radians().cos().max(0.01);
            let env = AABB::from_corners([p[0] - dlon, p[1] - dlat], [p[0] + dlon, p[1] + dlat]);
            for z in self.tree.locate_in_envelope(&env) {
                let d = haversine(p[1], p[0], z.geom()[1], z.geom()[0]);
                if d <= radius_m {
                    let e = best.entry(z.data).or_insert((f64::MAX, 0.0));
                    if d < e.0 {
                        *e = (d, at / 1000.0);
                    }
                }
            }
        }
        let mut hits: Vec<GeoHit> = best
            .into_iter()
            .map(|(i, (d, at))| self.hit(i, d, Some(at)))
            .collect();
        hits.sort_by(|a, b| a.at_km.unwrap_or(0.0).total_cmp(&b.at_km.unwrap_or(0.0)));
        hits.truncate(limit);
        hits
    }
}

/// The shared index: loaded on first use, replaced after a geo job.
#[derive(Default)]
pub struct SharedGeo {
    dir: std::path::PathBuf,
    index: RwLock<Option<std::sync::Arc<GeoIndex>>>,
}

impl SharedGeo {
    pub fn new(dir: std::path::PathBuf) -> SharedGeo {
        SharedGeo {
            dir,
            index: RwLock::new(None),
        }
    }

    pub fn get(&self) -> std::sync::Arc<GeoIndex> {
        if let Some(g) = self.index.read().unwrap().clone() {
            return g;
        }
        let g = std::sync::Arc::new(GeoIndex::load(&self.dir));
        *self.index.write().unwrap() = Some(g.clone());
        g
    }

    pub fn reload(&self) {
        *self.index.write().unwrap() = None;
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}
