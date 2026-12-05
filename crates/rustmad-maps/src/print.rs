//! Printed map pages along a route and the UTM grid drawn on them.

use crate::error::MapsError;
use crate::geo::{from_utm, mgrs, to_utm_zone, zone_of, Utm};
use serde::Serialize;
use serde_json::{json, Value};

/// Map area on A4 portrait, metres of paper.
pub const PAPER_W_M: f64 = 0.18;
pub const PAPER_H_M: f64 = 0.25;
/// Most grid lines in one request.
pub const MAX_GRID_LINES: usize = 200;
/// Widest grid area: two UTM zones in longitude, 10 degrees in latitude.
pub const MAX_SPAN_DEG: f64 = 12.0;
pub const MAX_LAT_SPAN_DEG: f64 = 10.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Page {
    pub number: usize,
    /// west, south, east, north.
    pub bbox: [f64; 4],
    pub mgrs_sw: String,
    pub mgrs_ne: String,
}

const M_PER_DEG: f64 = 111_320.0;

/// Paper-size box (`w_m` × `h_m` on the ground) centred on `(lon, lat)`.
fn paper_box(lon: f64, lat: f64, w_m: f64, h_m: f64) -> [f64; 4] {
    let dlat = h_m / 2.0 / M_PER_DEG;
    let dlon = w_m / 2.0 / (M_PER_DEG * lat.to_radians().cos().max(0.01));
    [lon - dlon, lat - dlat, lon + dlon, lat + dlat]
}

/// Cut the route (`[lon, lat]` points) into pages at one scale (1 : `scale`).
/// Each page is a paper-size box around a run of consecutive points that fits in it.
pub fn pages(geometry: &[[f64; 2]], scale: f64) -> Vec<Page> {
    let (w_m, h_m) = (PAPER_W_M * scale, PAPER_H_M * scale);
    // A small margin so the line does not touch the page edge.
    let (fit_w, fit_h) = (w_m * 0.9, h_m * 0.9);
    let mut out = Vec::new();
    let mut i = 0;
    while i < geometry.len() {
        let (mut w, mut s, mut e, mut n) = (
            geometry[i][0],
            geometry[i][1],
            geometry[i][0],
            geometry[i][1],
        );
        let mut j = i + 1;
        while j < geometry.len() {
            let p = geometry[j];
            let (w2, s2, e2, n2) = (w.min(p[0]), s.min(p[1]), e.max(p[0]), n.max(p[1]));
            let mid = (s2 + n2) / 2.0;
            let width = (e2 - w2) * M_PER_DEG * mid.to_radians().cos();
            let height = (n2 - s2) * M_PER_DEG;
            if width > fit_w || height > fit_h {
                break;
            }
            (w, s, e, n) = (w2, s2, e2, n2);
            j += 1;
        }
        let bbox = paper_box((w + e) / 2.0, (s + n) / 2.0, w_m, h_m);
        out.push(Page {
            number: out.len() + 1,
            bbox,
            mgrs_sw: mgrs(bbox[1], bbox[0], 3),
            mgrs_ne: mgrs(bbox[3], bbox[2], 3),
        });
        // The next page starts at the last point of this one: the line continues.
        i = if j >= geometry.len() {
            j
        } else {
            (j - 1).max(i + 1)
        };
    }
    out
}

/// UTM grid lines (every `step_m` metres) over `bbox`, in the zone of its centre, as
/// GeoJSON lines with `axis` (`e`/`n`) and a `label` in km.
pub fn grid(bbox: [f64; 4], step_m: f64) -> Result<Value, MapsError> {
    let [w, s, e, n] = bbox;
    let finite = bbox.iter().all(|x| x.is_finite()) && step_m.is_finite();
    let lon_ok = (-180.0..=180.0).contains(&w) && (-180.0..=180.0).contains(&e);
    let lat_ok = (-80.0..=84.0).contains(&s) && (-80.0..=84.0).contains(&n);
    if !(finite
        && lon_ok
        && lat_ok
        && w < e
        && s < n
        && e - w <= MAX_SPAN_DEG
        && n - s <= MAX_LAT_SPAN_DEG)
        || step_m < 100.0
    {
        return Err(MapsError::Invalid("bad bbox or step".into()));
    }
    let zone = zone_of((w + e) / 2.0);
    let north = (s + n) / 2.0 >= 0.0;
    let corners = [(s, w), (s, e), (n, w), (n, e)].map(|(la, lo)| to_utm_zone(la, lo, zone));
    let (e0, e1) = corners.iter().fold((f64::MAX, f64::MIN), |a, c| {
        (a.0.min(c.easting), a.1.max(c.easting))
    });
    let (n0, n1) = corners.iter().fold((f64::MAX, f64::MIN), |a, c| {
        (a.0.min(c.northing), a.1.max(c.northing))
    });
    // Count the lines before building them.
    let range = |lo: f64, hi: f64| ((lo / step_m).ceil() as i64, (hi / step_m).floor() as i64);
    let ((ea, eb), (na, nb)) = (range(e0, e1), range(n0, n1));
    let count = (eb - ea + 1).max(0) + (nb - na + 1).max(0);
    if count > MAX_GRID_LINES as i64 {
        return Err(MapsError::Invalid("grid too dense for this area".into()));
    }
    let es: Vec<f64> = (ea..=eb).map(|k| k as f64 * step_m).collect();
    let ns: Vec<f64> = (na..=nb).map(|k| k as f64 * step_m).collect();
    const SEG: usize = 16;
    let pt = |easting: f64, northing: f64| {
        let (la, lo) = from_utm(&Utm {
            zone,
            north,
            easting,
            northing,
        });
        json!([lo, la])
    };
    let mut feats = Vec::new();
    for &x in &es {
        let coords: Vec<Value> = (0..=SEG)
            .map(|k| pt(x, n0 + (n1 - n0) * k as f64 / SEG as f64))
            .collect();
        feats.push(json!({"type": "Feature", "properties": {"axis": "e", "label": format!("{:.0}", x / 1000.0)},
            "geometry": {"type": "LineString", "coordinates": coords}}));
    }
    for &y in &ns {
        let coords: Vec<Value> = (0..=SEG)
            .map(|k| pt(e0 + (e1 - e0) * k as f64 / SEG as f64, y))
            .collect();
        feats.push(json!({"type": "Feature", "properties": {"axis": "n", "label": format!("{:.0}", y / 1000.0)},
            "geometry": {"type": "LineString", "coordinates": coords}}));
    }
    Ok(json!({"type": "FeatureCollection", "zone": zone, "features": feats}))
}
