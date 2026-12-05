//! Geo index of library articles: coordinates from the ZIM article HTML.
//!
//! Sources, first found wins: the page `<meta name="geo.position" content="lat;lon">`
//! (Kiwix/mwoffliner ZIMs), the `geo` microformat (`<span class="geo">lat; lon</span>`),
//! a geohack link (`…geohack.php?params=45_48_47_N_15_58_39_E…`), the `data-param` of
//! the coordinates template (mwoffliner keeps it, drops the geohack link).

/// Article coordinates (lat, lon) from its HTML; none if absent or out of range.
pub fn coords(html: &str) -> Option<(f64, f64)> {
    geo_meta(html)
        .or_else(|| geo_span(html))
        .or_else(|| geohack(html))
        .or_else(|| data_param(html))
        .filter(|(lat, lon)| (-90.0..=90.0).contains(lat) && (-180.0..=180.0).contains(lon))
}

/// The whole tag around byte `at` and the value of its attribute `name`.
fn tag_attr<'a>(html: &'a str, at: usize, name: &str) -> Option<&'a str> {
    let start = html[..at].rfind('<')?;
    let end = html[at..].find('>')? + at;
    let tag = &html[start..end];
    let key = format!("{name}=\"");
    let v = tag.find(&key)? + key.len();
    let len = tag[v..].find('"')?;
    Some(&tag[v..v + len])
}

fn geo_meta(html: &str) -> Option<(f64, f64)> {
    let at = html.find(r#"name="geo.position""#)?;
    let mut parts = tag_attr(html, at, "content")?.split(';');
    let lat = parts.next()?.trim().parse().ok()?;
    let lon = parts.next()?.trim().parse().ok()?;
    Some((lat, lon))
}

fn data_param(html: &str) -> Option<(f64, f64)> {
    let at = html.find(r#"class="coordinates"#)?;
    params(tag_attr(html, at, "data-param")?)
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
    params(&html[p..end])
}

/// Geohack `params`: `45_48_47_N_15_58_39_E_…` or `43.508_N_16.44_E_…`.
fn params(s: &str) -> Option<(f64, f64)> {
    let toks: Vec<&str> = s.split('_').collect();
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
    let r = crate::zim_reader::ZimReader::open(zim).map_err(|e| e.to_string())?;
    let ids = r.article_ids().map_err(|e| e.to_string())?;
    let total = ids.len();
    scan_book(&r, ids, out, &|i| progress(i, total))
}

/// Write `out` from the listed `ids` of an open ZIM; `progress(done)` every 1000
/// articles and at the end.
fn scan_book(
    r: &crate::zim_reader::ZimReader,
    ids: Vec<u32>,
    out: &Path,
    progress: &dyn Fn(usize),
) -> Result<usize, String> {
    use std::io::Write;
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = out.with_extension("jsonl.tmp");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp).map_err(|e| e.to_string())?);
    let mut n = 0;
    let total = ids.len();
    for (i, id) in ids.into_iter().enumerate() {
        if i % 1000 == 0 {
            progress(i);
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
    progress(total);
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
    /// Refuses non-finite or out-of-range input and lines that need too many samples.
    pub fn along(
        &self,
        line: &[[f64; 2]],
        radius_m: f64,
        limit: usize,
    ) -> Result<Vec<GeoHit>, String> {
        if line.len() > MAX_LINE_POINTS {
            return Err(format!("at most {MAX_LINE_POINTS} line points"));
        }
        if !(radius_m.is_finite() && (1.0..=MAX_ALONG_RADIUS_M).contains(&radius_m)) {
            return Err(format!("radius must be 1…{MAX_ALONG_RADIUS_M} m"));
        }
        let ok = |p: &[f64; 2]| {
            p[0].is_finite()
                && p[1].is_finite()
                && (-180.0..=180.0).contains(&p[0])
                && (-90.0..=90.0).contains(&p[1])
        };
        if !line.iter().all(ok) {
            return Err("bad line coordinates".into());
        }
        // Samples at half the radius (not closer than 50 m); count them before any work.
        let spacing = (radius_m / 2.0).max(50.0);
        let mut total = 1usize;
        for w in line.windows(2) {
            let seg = haversine(w[0][1], w[0][0], w[1][1], w[1][0]);
            total = total.saturating_add((seg / spacing).ceil().max(1.0) as usize);
            if total > MAX_ALONG_SAMPLES {
                return Err("line too long for this radius".into());
            }
        }
        let mut best: std::collections::HashMap<usize, (f64, f64)> = Default::default();
        let dlat = radius_m / 111_320.0;
        // Work budget: envelope candidates examined over all samples.
        let mut budget = MAX_ALONG_CANDIDATES;
        let mut last: Option<[f64; 2]> = None;
        let mut visit = |p: [f64; 2], at: f64| -> Result<(), String> {
            // A sample closer than `spacing` to the last one adds nothing new.
            if last.is_some_and(|q| haversine(q[1], q[0], p[1], p[0]) < spacing) {
                return Ok(());
            }
            last = Some(p);
            let dlon = (dlat / p[1].to_radians().cos().max(0.01)).min(10.0);
            let env = AABB::from_corners([p[0] - dlon, p[1] - dlat], [p[0] + dlon, p[1] + dlat]);
            for z in self.tree.locate_in_envelope(&env) {
                budget = budget
                    .checked_sub(1)
                    .ok_or("too much work for one request")?;
                let d = haversine(p[1], p[0], z.geom()[1], z.geom()[0]);
                if d <= radius_m {
                    let e = best.entry(z.data).or_insert((f64::MAX, 0.0));
                    if d < e.0 {
                        *e = (d, at / 1000.0);
                    }
                }
            }
            Ok(())
        };
        let mut along = 0.0;
        if let Some(first) = line.first() {
            visit(*first, 0.0)?;
        }
        for w in line.windows(2) {
            let (q, p) = (w[0], w[1]);
            let seg = haversine(q[1], q[0], p[1], p[0]);
            // A zero-length segment adds no sample.
            let steps = (seg / spacing).ceil() as usize;
            for k in 1..=steps {
                let t = k as f64 / steps as f64;
                visit(
                    [q[0] + (p[0] - q[0]) * t, q[1] + (p[1] - q[1]) * t],
                    along + seg * t,
                )?;
            }
            along += seg;
        }
        let hits: Vec<GeoHit> = best
            .into_iter()
            .map(|(i, (d, at))| self.hit(i, d, Some(at)))
            .collect();
        Ok(spread(hits, along / 1000.0, limit))
    }
}

/// At most `limit` hits in route order. With more hits than `limit`, the route is cut
/// into `limit` equal parts and the parts give hits in turns (nearest to the line
/// first), so a dense city at the start does not hide the rest of the route.
fn spread(mut hits: Vec<GeoHit>, len_km: f64, limit: usize) -> Vec<GeoHit> {
    let at = |h: &GeoHit| h.at_km.unwrap_or(0.0);
    if hits.len() > limit && limit > 0 {
        let mut parts: Vec<Vec<GeoHit>> = vec![Vec::new(); limit];
        for h in hits.drain(..) {
            let k = if len_km > 0.0 {
                ((at(&h) / len_km * limit as f64) as usize).min(limit - 1)
            } else {
                0
            };
            parts[k].push(h);
        }
        for p in &mut parts {
            // Farthest last: `pop` takes the nearest.
            p.sort_by_key(|h| std::cmp::Reverse(h.dist_m));
        }
        while hits.len() < limit {
            for p in &mut parts {
                if hits.len() < limit {
                    if let Some(h) = p.pop() {
                        hits.push(h);
                    }
                }
            }
        }
    }
    hits.truncate(limit);
    hits.sort_by(|a, b| at(a).total_cmp(&at(b)));
    hits
}

/// Limits of `along` (request size and work).
pub const MAX_LINE_POINTS: usize = 20_000;
pub const MAX_ALONG_SAMPLES: usize = 200_000;
pub const MAX_ALONG_RADIUS_M: f64 = 20_000.0;
pub const MAX_ALONG_CANDIDATES: usize = 2_000_000;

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

/// Build `<geo_root>/geo/<book>.jsonl` for every `*.zim` in `library_dir`; files of books
/// no longer in the library are removed. `progress(articles done, articles in all books)`:
/// every book is listed first, so one big book shows real progress. Returns articles found.
pub fn build_library(
    library_dir: &Path,
    geo_root: &Path,
    progress: &dyn Fn(usize, usize),
) -> Result<usize, String> {
    let mut zims: Vec<std::path::PathBuf> = std::fs::read_dir(library_dir)
        .map_err(|e| format!("{}: {e}", library_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "zim"))
        .collect();
    zims.sort();
    let out_dir = geo_root.join("geo");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let stems: std::collections::BTreeSet<String> = zims
        .iter()
        .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .collect();
    if let Ok(rd) = std::fs::read_dir(&out_dir) {
        for e in rd.flatten() {
            let p = e.path();
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if p.extension().is_some_and(|x| x == "jsonl") && !stems.contains(&stem) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let mut books = Vec::with_capacity(zims.len());
    for zim in &zims {
        let r = crate::zim_reader::ZimReader::open(zim).map_err(|e| e.to_string())?;
        let ids = r.article_ids().map_err(|e| e.to_string())?;
        books.push((zim, r, ids));
    }
    let total: usize = books.iter().map(|b| b.2.len()).sum();
    progress(0, total);
    let (mut n, mut before) = (0, 0);
    for (zim, r, ids) in books {
        let stem = zim.file_stem().and_then(|s| s.to_str()).unwrap_or("book");
        let len = ids.len();
        n += scan_book(&r, ids, &out_dir.join(format!("{stem}.jsonl")), &|i| {
            progress(before + i, total)
        })?;
        before += len;
    }
    Ok(n)
}

/// Reader link of a hit.
pub fn reader_link(book: &str, path: &str) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    // Unreserved characters stay as they are.
    const SET: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    format!(
        "/reader?book={}&path={}",
        utf8_percent_encode(book, SET),
        utf8_percent_encode(path, SET)
    )
}
