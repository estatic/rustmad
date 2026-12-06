//! Leg check of a hand-made sea route: depth against draft + margin, land, hazards,
//! missing or coarse depth data. The check helps; it never calls a leg "safe".

use super::depth::{Depths, Source};
use super::index::{dist_m, seg_dist_m};
use super::magnetic::declination;
use super::{SeaData, SeaKind, SeaObject};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

const EARTH_M: f64 = 6_371_008.8;
const NM: f64 = 1852.0;
/// At most this many depth samples per leg.
pub const MAX_SAMPLES: usize = 20_000;
/// A leg end this close to the coast is a harbour point (it may lie just inside the
/// coastline edge).
pub const END_TOLERANCE_M: f64 = 30.0;
/// The crossing next to a harbour end is its edge when it is this close to the end
/// (a point 20 m inland reached at 8° or more).
pub const END_CROSSING_M: f64 = 150.0;
/// Longest leg the check accepts: a coastal passage is split into legs.
pub const MAX_LEG_NM: f64 = 300.0;

/// Great-circle length of a leg (`[lon, lat]` ends) in nautical miles.
pub fn leg_nm(p: [f64; 2], q: [f64; 2]) -> f64 {
    Arc::new(p, q).len_m() / NM
}

/// Depth grids coarser than this give a `Coarse` warning.
const COARSE_CELL_M: f64 = 200.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Beginner,
    Experienced,
    Custom,
}

/// Boat and experience settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boat {
    pub draft_m: f64,
    pub speed_kn: f64,
    /// Under-keel margin.
    pub margin_m: f64,
    /// Hazards closer than this to a leg are reported.
    pub hazard_m: f64,
    /// Warnings must be acknowledged before printing.
    pub ack_before_print: bool,
}

impl Boat {
    /// Defaults of a profile; Custom starts from the Beginner values.
    pub fn profile(p: Profile, draft_m: f64) -> Boat {
        let (margin_m, hazard_m, ack) = match p {
            Profile::Beginner | Profile::Custom => (1.0, 200.0, true),
            Profile::Experienced => (0.5, 50.0, false),
        };
        Boat {
            draft_m,
            speed_kn: 5.0,
            margin_m,
            hazard_m,
            ack_before_print: ack,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WarnKind {
    Land,
    Shallow,
    Hazard(SeaKind),
    NoData,
    Coarse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Warning {
    pub kind: WarnKind,
    pub lat: f64,
    pub lon: f64,
    /// Distance from the leg (hazards), else 0.
    pub dist_m: f64,
    /// "EMODnet", "GEBCO", "OSM" or "none".
    pub source: String,
    pub accuracy: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LegReport {
    /// `[lon, lat]`.
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub course_true: f64,
    pub course_mag: f64,
    pub dist_nm: f64,
    pub time_min: f64,
    /// Least depth, its `[lon, lat]` and source.
    pub least_depth: Option<(f32, [f64; 2], String)>,
    pub warnings: Vec<Warning>,
    pub status: Status,
    /// Depth samples taken along the leg.
    pub samples: usize,
}

fn unit(p: [f64; 2]) -> [f64; 3] {
    let (lon, lat) = (p[0].to_radians(), p[1].to_radians());
    [lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()]
}

fn to_lonlat(v: [f64; 3]) -> [f64; 2] {
    [
        v[1].atan2(v[0]).to_degrees(),
        v[2].atan2(v[0].hypot(v[1])).to_degrees(),
    ]
}

/// Great-circle points between two `[lon, lat]` points.
struct Arc {
    a: [f64; 3],
    b: [f64; 3],
    /// Central angle, radians.
    d: f64,
}

impl Arc {
    fn new(p: [f64; 2], q: [f64; 2]) -> Arc {
        let (a, b) = (unit(p), unit(q));
        let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
        let cross = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let d = (cross[0].hypot(cross[1]).hypot(cross[2])).atan2(dot);
        Arc { a, b, d }
    }

    fn len_m(&self) -> f64 {
        self.d * EARTH_M
    }

    fn at(&self, t: f64) -> [f64; 2] {
        if self.d < 1e-12 {
            return to_lonlat(self.a);
        }
        let s = self.d.sin();
        let (wa, wb) = (((1.0 - t) * self.d).sin() / s, (t * self.d).sin() / s);
        to_lonlat([
            wa * self.a[0] + wb * self.b[0],
            wa * self.a[1] + wb * self.b[1],
            wa * self.a[2] + wb * self.b[2],
        ])
    }
}

/// Initial great-circle course, degrees true 0…360.
fn course(p: [f64; 2], q: [f64; 2]) -> f64 {
    let (l1, f1, l2, f2) = (
        p[0].to_radians(),
        p[1].to_radians(),
        q[0].to_radians(),
        q[1].to_radians(),
    );
    let dl = l2 - l1;
    let y = dl.sin() * f2.cos();
    let x = f1.cos() * f2.sin() - f1.sin() * f2.cos() * dl.cos();
    y.atan2(x).to_degrees().rem_euclid(360.0)
}

/// One decimal, 0…360 (360.0 → 0.0).
fn deg1(x: f64) -> f64 {
    let r = (x.rem_euclid(360.0) * 10.0).round() / 10.0;
    if r >= 360.0 {
        0.0
    } else {
        r
    }
}

fn grid_text(s: Source) -> String {
    format!(
        "depth grid ≈ {:.0} m — shoals and rocks smaller than a cell are not in it",
        s.cell_m()
    )
}

fn warning(kind: WarnKind, p: [f64; 2], dist_m: f64, source: &str, accuracy: String) -> Warning {
    Warning {
        kind,
        lat: p[1],
        lon: p[0],
        dist_m,
        source: source.to_string(),
        accuracy,
    }
}

/// Check each leg of `points` (`[lon, lat]`).
pub fn check(
    points: &[[f64; 2]],
    boat: &Boat,
    depths: &Depths,
    sea: &SeaData,
    year: f64,
) -> Vec<LegReport> {
    points
        .windows(2)
        .map(|w| leg(w[0], w[1], boat, depths, sea, year))
        .collect()
}

fn leg(
    p: [f64; 2],
    q: [f64; 2],
    boat: &Boat,
    depths: &Depths,
    sea: &SeaData,
    year: f64,
) -> LegReport {
    let arc = Arc::new(p, q);
    let len = arc.len_m();
    let finest = depths
        .0
        .iter()
        .map(|g| g.source().cell_m())
        .fold(Source::Emodnet.cell_m(), f64::min);
    let mut segs = (len / (finest / 2.0)).ceil().max(1.0) as usize;
    let thinned = segs + 1 > MAX_SAMPLES;
    if thinned {
        segs = MAX_SAMPLES - 1;
    }
    let step = len / segs as f64;
    // The ends exactly as given (the arc formula adds rounding noise).
    let pts: Vec<[f64; 2]> = (0..=segs)
        .map(|i| match i {
            0 => p,
            i if i == segs => q,
            i => arc.at(i as f64 / segs as f64),
        })
        .collect();

    let mut warnings = Vec::new();
    let need = (boat.draft_m + boat.margin_m) as f32;

    // Land: every coastline crossing on the leg. An end within END_TOLERANCE_M of the
    // coast is a harbour point: the one crossing next to it (within END_CROSSING_M)
    // is its harbour edge, not land on the way.
    let mut hits: Vec<[f64; 2]> = Vec::new();
    for s in pts.windows(2) {
        if (s[1][0] - s[0][0]).abs() > 180.0 {
            continue; // crosses the antimeridian
        }
        for x in sea.crossings(s[0], s[1]) {
            if hits
                .last()
                .is_none_or(|l| dist_m(l[1], l[0], x[1], x[0]) > 1.0)
            {
                hits.push(x);
            }
        }
    }
    let harbour_end = |end: [f64; 2], x: [f64; 2]| {
        sea.coast_dist_m(end[1], end[0], END_TOLERANCE_M).is_some()
            && dist_m(end[1], end[0], x[1], x[0]) <= END_CROSSING_M
    };
    if hits.first().is_some_and(|&x| harbour_end(p, x)) {
        hits.remove(0);
    }
    if hits.last().is_some_and(|&x| harbour_end(q, x)) {
        hits.pop();
    }
    if let Some(&x) = hits.first() {
        warnings.push(warning(
            WarnKind::Land,
            x,
            0.0,
            "OSM",
            "coastline from OpenStreetMap".into(),
        ));
    }

    // Depth along the leg.
    let mut least: Option<(f32, [f64; 2], Source)> = None;
    let mut shallow_run: Option<(f32, [f64; 2], Source)> = None;
    let mut in_gap = false;
    let mut coarse: Option<([f64; 2], Source)> = None;
    let flush = |run: &mut Option<(f32, [f64; 2], Source)>, out: &mut Vec<Warning>| {
        if let Some((_, at, s)) = run.take() {
            out.push(warning(WarnKind::Shallow, at, 0.0, s.name(), grid_text(s)));
        }
    };
    let mut gaps = Vec::new();
    for &x in &pts {
        match depths.sample(x[1], x[0]) {
            Some((d, s)) => {
                in_gap = false;
                if least.is_none_or(|(l, _, _)| d < l) {
                    least = Some((d, x, s));
                }
                if s.cell_m() > COARSE_CELL_M && coarse.is_none() {
                    coarse = Some((x, s));
                }
                if d < need {
                    if shallow_run.is_none_or(|(l, _, _)| d < l) {
                        shallow_run = Some((d, x, s));
                    }
                } else {
                    flush(&mut shallow_run, &mut warnings);
                }
            }
            None => {
                flush(&mut shallow_run, &mut warnings);
                if !in_gap {
                    gaps.push(x);
                }
                in_gap = true;
            }
        }
    }
    flush(&mut shallow_run, &mut warnings);

    // Hazards: one warning per object (a reef way: its nearest node).
    let mut near: HashMap<(i64, SeaKind), (f64, &SeaObject)> = HashMap::new();
    for (i, &x) in pts.iter().enumerate() {
        for o in sea.near(x[1], x[0], boat.hazard_m + step.min(100.0)) {
            if !o.kind.is_hazard() {
                continue;
            }
            let op = [o.lon, o.lat];
            let mut d = seg_dist_m(op, x, x);
            if i > 0 {
                d = d.min(seg_dist_m(op, pts[i - 1], x));
            }
            if i + 1 < pts.len() {
                d = d.min(seg_dist_m(op, x, pts[i + 1]));
            }
            let e = near.entry((o.osm, o.kind)).or_insert((d, o));
            if d < e.0 {
                *e = (d, o);
            }
        }
    }
    let mut hazards: Vec<(f64, &SeaObject)> = near
        .into_values()
        .filter(|(d, _)| *d <= boat.hazard_m)
        .collect();
    hazards.sort_by(|a, b| a.0.total_cmp(&b.0));
    let close_hazard = hazards.iter().any(|(d, _)| *d <= boat.hazard_m / 2.0);
    for (d, o) in &hazards {
        warnings.push(warning(
            WarnKind::Hazard(o.kind),
            [o.lon, o.lat],
            *d,
            "OSM",
            "position from OpenStreetMap (OpenSeaMap)".into(),
        ));
    }

    for g in &gaps {
        warnings.push(warning(
            WarnKind::NoData,
            *g,
            0.0,
            "none",
            "no depth data here".into(),
        ));
    }
    if let Some((x, s)) = coarse {
        warnings.push(warning(WarnKind::Coarse, x, 0.0, s.name(), grid_text(s)));
    }
    if thinned {
        warnings.push(warning(
            WarnKind::Coarse,
            p,
            0.0,
            "none",
            format!("leg too long: depth sampled every {step:.0} m — split it"),
        ));
    }

    let danger = warnings
        .iter()
        .any(|w| matches!(w.kind, WarnKind::Land | WarnKind::Shallow))
        || close_hazard;
    let status = if danger {
        Status::Danger
    } else if warnings.is_empty() {
        Status::Ok
    } else {
        Status::Warn
    };
    let ct = course(p, q);
    let dist_nm = len / NM;
    LegReport {
        from: p,
        to: q,
        course_true: deg1(ct),
        course_mag: deg1(ct - declination(p[1], p[0], year)),
        dist_nm,
        time_min: dist_nm / boat.speed_kn * 60.0,
        least_depth: least.map(|(d, x, s)| (d, x, s.name().to_string())),
        warnings,
        status,
        samples: pts.len(),
    }
}
