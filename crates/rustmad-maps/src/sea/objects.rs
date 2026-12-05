//! Sea objects and the coastline from OSM elements, in two passes like `graph::build`:
//! ways first (keep the node refs we need), then nodes.

use super::{CoastSeg, SeaKind, SeaObject};
use crate::graph::Elem;
use std::collections::{HashMap, HashSet};

fn get<'a>(tags: &'a [(String, String)], key: &str) -> Option<&'a str> {
    tags.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// The sea kind of an element by its tags; `None` — not a sea object.
pub fn kind_of(tags: &[(String, String)]) -> Option<SeaKind> {
    if let Some(t) = get(tags, "seamark:type") {
        return Some(match t {
            t if t.starts_with("light_") => SeaKind::Light,
            t if t.starts_with("buoy_") => SeaKind::Buoy,
            t if t.starts_with("beacon_") => SeaKind::Beacon,
            "harbour" => SeaKind::Harbour,
            "anchorage" | "anchor_berth" => SeaKind::Anchorage,
            "rock" => SeaKind::Rock,
            "wreck" => SeaKind::Wreck,
            "obstruction" => SeaKind::Obstruction,
            _ => SeaKind::Other,
        });
    }
    if get(tags, "leisure") == Some("marina") {
        return Some(SeaKind::Marina);
    }
    if matches!(get(tags, "natural"), Some("reef" | "shoal")) {
        return Some(SeaKind::Shoal);
    }
    None
}

fn colour(c: &str) -> String {
    c.split(';')
        .map(|c| match c.trim() {
            "white" => "W",
            "red" => "R",
            "green" => "G",
            "yellow" => "Y",
            "blue" => "Bu",
            "orange" => "Or",
            "violet" => "Vi",
            "amber" => "Am",
            other => other,
        })
        .collect()
}

/// Light character text, e.g. "Fl(2) W 10s 15m 8M", from `seamark:light:*` (or, for a
/// sector light, from `seamark:light:1:*`). Missing parts are left out.
pub fn light_text(tags: &[(String, String)]) -> Option<String> {
    // Plain keys only when they carry the text: `seamark:light:reference` and the
    // like sit beside the sector keys too.
    const PARTS: [&str; 6] = ["character", "group", "colour", "period", "height", "range"];
    let plain = PARTS
        .iter()
        .any(|p| get(tags, &format!("seamark:light:{p}")).is_some());
    let prefix = if plain {
        "seamark:light:"
    } else {
        "seamark:light:1:"
    };
    let part = |k: &str| {
        get(tags, &format!("{prefix}{k}"))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let mut out: Vec<String> = Vec::new();
    match (part("character"), part("group")) {
        (Some(c), Some(g)) => out.push(format!("{c}({g})")),
        (Some(c), None) => out.push(c.to_string()),
        _ => {}
    }
    if let Some(c) = part("colour") {
        out.push(colour(c));
    }
    if let Some(p) = part("period") {
        out.push(format!("{p}s"));
    }
    if let Some(h) = part("height") {
        out.push(format!("{h}m"));
    }
    if let Some(r) = part("range") {
        out.push(format!("{r}M"));
    }
    (!out.is_empty()).then(|| out.join(" "))
}

fn name(tags: &[(String, String)]) -> Option<String> {
    get(tags, "seamark:name")
        .or_else(|| get(tags, "name"))
        .map(str::to_string)
}

/// Spacing of the points made along a hazard way (reef, obstruction line).
pub const HAZARD_STEP_M: f64 = 10.0;

/// A sea way kept from pass 1.
struct SeaWay {
    kind: SeaKind,
    name: Option<String>,
    light: Option<String>,
    osm: i64,
    refs: Vec<i64>,
}

/// Sea objects and coastline segments. Hazard ways give one object per node (distance
/// checks see the whole line); other ways give one object at their first node.
pub fn extract(
    mut ways: impl FnMut(&mut dyn FnMut(Elem)),
    mut nodes: impl FnMut(&mut dyn FnMut(Elem)),
) -> (Vec<SeaObject>, Vec<CoastSeg>) {
    let mut sea_ways: Vec<SeaWay> = Vec::new();
    let mut coast_ways: Vec<Vec<i64>> = Vec::new();
    let mut need: HashSet<i64> = HashSet::new();
    ways(&mut |e| {
        let Elem::Way { id, refs, tags } = e else {
            return;
        };
        if refs.is_empty() {
            return;
        }
        if get(&tags, "natural") == Some("coastline") {
            need.extend(&refs);
            coast_ways.push(refs);
        } else if let Some(kind) = kind_of(&tags) {
            let refs = if kind.is_hazard() {
                refs
            } else {
                vec![refs[0]]
            };
            need.extend(&refs);
            sea_ways.push(SeaWay {
                kind,
                name: name(&tags),
                light: light_text(&tags),
                osm: id,
                refs,
            });
        }
    });

    let mut objs = Vec::new();
    let mut pos: HashMap<i64, [f64; 2]> = HashMap::with_capacity(need.len());
    nodes(&mut |e| {
        let Elem::Node { id, lat, lon, tags } = e else {
            return;
        };
        if need.contains(&id) {
            pos.insert(id, [lon, lat]);
        }
        if let Some(kind) = kind_of(&tags) {
            objs.push(SeaObject {
                kind,
                lat,
                lon,
                name: name(&tags),
                light: light_text(&tags),
                osm: id,
            });
        }
    });

    for w in sea_ways {
        let line: Vec<[f64; 2]> = w.refs.iter().filter_map(|r| pos.get(r).copied()).collect();
        let mut push = |[lon, lat]: [f64; 2]| {
            objs.push(SeaObject {
                kind: w.kind,
                lat,
                lon,
                name: w.name.clone(),
                light: w.light.clone(),
                osm: w.osm,
            })
        };
        if let Some(&first) = line.first() {
            push(first);
        }
        // Hazard lines: a point every ≤ HAZARD_STEP_M, so a leg through the line between
        // two far nodes still passes close to a point.
        for s in line.windows(2) {
            let d = super::index::dist_m(s[0][1], s[0][0], s[1][1], s[1][0]);
            let n = (d / HAZARD_STEP_M).ceil().clamp(1.0, 10_000.0) as usize;
            for i in 1..=n {
                let t = i as f64 / n as f64;
                push([
                    s[0][0] + t * (s[1][0] - s[0][0]),
                    s[0][1] + t * (s[1][1] - s[0][1]),
                ]);
            }
        }
    }
    let mut coast = Vec::new();
    for refs in coast_ways {
        for p in refs.windows(2) {
            if let (Some(&a), Some(&b)) = (pos.get(&p[0]), pos.get(&p[1])) {
                coast.push(CoastSeg { a, b });
            }
        }
    }
    (objs, coast)
}
