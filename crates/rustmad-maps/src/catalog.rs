//! Region catalog from the Geofabrik index (`index-v1.json`, with geometry).
//!
//! Only regions with a download link on `https://download.geofabrik.de/` and a geometry
//! (for the bounding box) are kept. The derived list is stored as `<dir>/catalog.json`.

use crate::config::Config;
use crate::error::MapsError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

const GEOFABRIK: &str = "https://download.geofabrik.de/";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub id: String,
    pub parent: Option<String>,
    pub name: String,
    pub pbf_url: String,
    /// west, south, east, north (degrees).
    pub bbox: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TreeNode {
    pub id: String,
    pub name: String,
    pub children: Vec<TreeNode>,
}

#[derive(Deserialize)]
struct Index {
    features: Vec<Feature>,
}

#[derive(Deserialize)]
struct Feature {
    properties: Props,
    geometry: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Props {
    id: String,
    #[serde(default)]
    parent: Option<String>,
    name: String,
    #[serde(default)]
    urls: BTreeMap<String, String>,
}

/// Parse the Geofabrik index; invalid regions are dropped.
pub fn parse_index(raw: &[u8]) -> Result<Vec<Region>, MapsError> {
    let idx: Index = serde_json::from_slice(raw)
        .map_err(|e| MapsError::Invalid(format!("Geofabrik index: {e}")))?;
    let mut out = Vec::new();
    for f in idx.features {
        let Some(pbf) = f.properties.urls.get("pbf") else {
            continue;
        };
        if !pbf.starts_with(GEOFABRIK) || pbf.contains("..") {
            continue;
        }
        let Some(bbox) = f
            .geometry
            .as_ref()
            .and_then(|g| g.get("coordinates"))
            .and_then(bbox_of)
        else {
            continue;
        };
        if !is_region_id(&f.properties.id) {
            continue;
        }
        out.push(Region {
            id: f.properties.id,
            parent: f.properties.parent,
            name: plain_name(&f.properties.name),
            pbf_url: pbf.clone(),
            bbox,
        });
    }
    if out.is_empty() {
        return Err(MapsError::Invalid(
            "Geofabrik index has no usable regions".into(),
        ));
    }
    Ok(out)
}

/// Geofabrik names carry HTML (`A<br />(B)`): tags become spaces, spaces collapse.
fn plain_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Geofabrik ids: `monaco`, `us/california`. Lowercase letters, digits, `-`, `_`, inner `/`.
pub fn is_region_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id.split('/').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        })
}

/// File name for a region's tiles (`/` → `__`).
pub fn file_stem(id: &str) -> String {
    id.replace('/', "__")
}

/// Min/max over all coordinate pairs of a (multi)polygon.
fn bbox_of(coords: &serde_json::Value) -> Option<[f64; 4]> {
    fn walk(v: &serde_json::Value, b: &mut [f64; 4], n: &mut usize) {
        let Some(a) = v.as_array() else { return };
        if let (Some(x), Some(y)) = (
            a.first().and_then(|x| x.as_f64()),
            a.get(1).and_then(|y| y.as_f64()),
        ) {
            b[0] = b[0].min(x);
            b[1] = b[1].min(y);
            b[2] = b[2].max(x);
            b[3] = b[3].max(y);
            *n += 1;
            return;
        }
        for c in a {
            walk(c, b, n);
        }
    }
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut n = 0;
    walk(coords, &mut b, &mut n);
    let valid = n > 0
        && (-180.0..=180.0).contains(&b[0])
        && (-180.0..=180.0).contains(&b[2])
        && (-90.0..=90.0).contains(&b[1])
        && (-90.0..=90.0).contains(&b[3]);
    valid.then_some(b)
}

fn children_of(regions: &[Region]) -> BTreeMap<&str, Vec<&Region>> {
    let ids: BTreeSet<&str> = regions.iter().map(|r| r.id.as_str()).collect();
    let mut m: BTreeMap<&str, Vec<&Region>> = BTreeMap::new();
    for r in regions {
        if let Some(p) = r.parent.as_deref().filter(|p| ids.contains(p)) {
            m.entry(p).or_default().push(r);
        }
    }
    for v in m.values_mut() {
        v.sort_by(|a, b| a.name.cmp(&b.name));
    }
    m
}

/// Region tree: roots are regions without a known parent; children sorted by name.
pub fn tree(regions: &[Region]) -> Vec<TreeNode> {
    let kids = children_of(regions);
    let ids: BTreeSet<&str> = regions.iter().map(|r| r.id.as_str()).collect();
    fn node(r: &Region, kids: &BTreeMap<&str, Vec<&Region>>) -> TreeNode {
        TreeNode {
            id: r.id.clone(),
            name: r.name.clone(),
            children: kids
                .get(r.id.as_str())
                .map(|v| v.iter().map(|c| node(c, kids)).collect())
                .unwrap_or_default(),
        }
    }
    let mut roots: Vec<&Region> = regions
        .iter()
        .filter(|r| r.parent.as_deref().is_none_or(|p| !ids.contains(p)))
        .collect();
    roots.sort_by(|a, b| a.name.cmp(&b.name));
    roots.into_iter().map(|r| node(r, &kids)).collect()
}

/// Picked ids → leaf regions (a parent stands for all its leaves); sorted, unique.
pub fn expand(regions: &[Region], picked: &[String]) -> Vec<String> {
    let kids = children_of(regions);
    let mut out = BTreeSet::new();
    fn leaves(id: &str, kids: &BTreeMap<&str, Vec<&Region>>, out: &mut BTreeSet<String>) {
        match kids.get(id) {
            Some(v) => v.iter().for_each(|c| leaves(&c.id, kids, out)),
            None => {
                out.insert(id.to_string());
            }
        }
    }
    for p in picked {
        if regions.iter().any(|r| &r.id == p) {
            leaves(p, &kids, &mut out);
        }
    }
    out.into_iter().collect()
}

pub fn catalog_path(cfg: &Config) -> PathBuf {
    cfg.dir.join("catalog.json")
}

/// The checks of [`parse_index`] again: a stored catalog may come from another node.
fn stored_region_ok(r: &Region) -> bool {
    let [w, s, e, n] = r.bbox;
    r.pbf_url.starts_with(GEOFABRIK)
        && !r.pbf_url.contains("..")
        && is_region_id(&r.id)
        && r.parent.as_deref().is_none_or(is_region_id)
        && [w, e].iter().all(|x| (-180.0..=180.0).contains(x))
        && [s, n].iter().all(|y| (-90.0..=90.0).contains(y))
}

/// Stored catalog; none yet → empty.
pub fn load(cfg: &Config) -> Result<Vec<Region>, MapsError> {
    match std::fs::read(catalog_path(cfg)) {
        Ok(raw) => serde_json::from_slice::<Vec<Region>>(&raw)
            .map(|v| {
                v.into_iter()
                    .filter(stored_region_ok)
                    .map(|mut r| {
                        r.name = plain_name(&r.name);
                        r
                    })
                    .collect()
            })
            .map_err(|e| MapsError::Invalid(format!("catalog.json: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// Download the index, keep the old catalog on any error. Returns the region count.
pub async fn refresh(cfg: &Config) -> Result<usize, MapsError> {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| MapsError::Http(e.to_string()))?;
    let resp = http
        .get(&cfg.catalog_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| MapsError::Http(e.to_string()))?;
    let raw = resp
        .bytes()
        .await
        .map_err(|e| MapsError::Http(e.to_string()))?;
    let regions = parse_index(&raw)?;
    std::fs::create_dir_all(&cfg.dir)?;
    let tmp = cfg.dir.join("catalog.json.tmp");
    let body = serde_json::to_vec(&regions).map_err(|e| MapsError::Io(e.to_string()))?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, catalog_path(cfg))?;
    Ok(regions.len())
}
