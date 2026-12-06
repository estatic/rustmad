//! MCP tools of the maps component. The core names them `maps_<name>`.
//! Read tools answer at once; write tools reach here only after a human confirmed them
//! in the core.

use crate::job::JobState;
use crate::selection::Selection;
use crate::{human_bytes, AppState};
use rustmad_component::mcp::Server;
use serde_json::json;
use std::sync::Arc;

const MAX_LINES: usize = 50;

const INSTRUCTIONS: &str = "Offline maps. `maps_regions` lists map regions (search with `query`), \
`maps_job` shows the download progress. `maps_route` gives a car route between `[lon, lat]` points with settings (allow, little, strong, forbid per road kind); routing needs the \"Routing\" layer downloaded. To download maps: `maps_select` (regions, max_zoom 10–14), \
then `maps_download`; both need a human confirmation. Region ids come from `maps_regions`. \
Sea (coastal sailing; needs the \"Sea\" layer): `maps_sea_check` checks a hand-made sea route leg by leg \
(course, distance, least depth, land, rocks, missing data) — read its warnings first and never call a leg safe \
when it says WARN or DANGER; `maps_sea_places` finds marinas, anchorages, harbours and lights.";

pub fn router(state: Arc<AppState>) -> axum::Router {
    let s1 = state.clone();
    let s2 = state.clone();
    let s3 = state.clone();
    let s4 = state.clone();
    let s5 = state.clone();
    let s6 = state.clone();
    let s7 = state.clone();
    let s8 = state.clone();
    let s9 = state.clone();
    let s10 = state.clone();
    let s12 = state.clone();
    let s13 = state.clone();
    let s11 = state;
    Server::new("Maps", INSTRUCTIONS)
        .tool(
            "regions",
            "List map regions: id, name, whether selected, download status. Optional `query` filters by id or name.",
            json!({"type": "object", "properties": {"query": {"type": "string"}}}),
            true,
            move |args| {
                let s = s1.clone();
                Box::pin(async move { Ok(regions(&s, args["query"].as_str())) })
            },
        )
        .tool(
            "job",
            "Progress of the map download: state, regions done, percent, time left.",
            json!({"type": "object", "properties": {}}),
            true,
            move |_| {
                let s = s2.clone();
                Box::pin(async move { Ok(job_line(&s)) })
            },
        )
        .tool(
            "select",
            "Choose map regions and the max zoom (10–14) for the next download. Returns the size estimate.",
            json!({"type": "object", "required": ["regions", "max_zoom"], "properties": {
                "regions": {"type": "array", "items": {"type": "string"}},
                "max_zoom": {"type": "integer", "minimum": 10, "maximum": 14}}}),
            false,
            move |args| {
                let s = s3.clone();
                Box::pin(async move {
                    let sel: Selection =
                        serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))?;
                    let e = s.select(&sel).map_err(|e| e.to_string())?;
                    Ok(format!(
                        "Selected {} region(s), up to zoom {}: about {} (free {}).",
                        e.regions.len(),
                        sel.max_zoom,
                        human_bytes(e.bytes),
                        human_bytes(e.free)
                    ))
                })
            },
        )
        .tool(
            "download",
            "Download the selected map regions (needs internet).",
            json!({"type": "object", "properties": {}}),
            false,
            move |_| {
                let s = s4.clone();
                Box::pin(async move {
                    s.download(true).map_err(|e| e.to_string())?;
                    Ok("Download started. Use maps_job for progress.".to_string())
                })
            },
        )
        .tool(
            "route",
            "Car route through points given as [lon, lat] or place names (start, optional via points, finish). Settings per road kind: allow, little, strong or forbid for motorway, trunk, primary, ferry, tunnel, bridge, track, people (roads near towns; forbid = avoid at almost any cost).",
            json!({"type": "object", "required": ["points"], "properties": {
                "points": {"type": "array", "description": "Each point is [lon, lat] or a place name (\"Split\", \"Загреб\").", "items": {}, "minItems": 2, "maxItems": crate::route::MAX_POINTS},
                "settings": {"type": "object"},
                "report": {"type": "boolean", "description": "Also list chokepoints (bridges, tunnels, ferries, borders, tolls) with fallback crossings."}}}),
            true,
            move |args| {
                let s = s5.clone();
                Box::pin(async move {
                    let want_report = args["report"].as_bool().unwrap_or(false);
                    // Hidden flag (not in the schema): the core asks for the line.
                    let want_geometry = args["geometry"].as_bool().unwrap_or(false);
                    let req: crate::RouteRequest =
                        serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))?;
                    let line = |r: &crate::route::Route| {
                        format!(
                            "Route: {} km, about {}; bridges {}, tunnels {}, ferries {}.",
                            (r.length_m + 500) / 1000,
                            duration(r.time_s),
                            r.bridges,
                            r.tunnels,
                            r.ferries
                        )
                    };
                    if want_geometry {
                        let r = s.route(req).await.map_err(|e| e.to_string())?;
                        return Ok(json!({"summary": line(&r), "geometry": r.geometry}).to_string());
                    }
                    if !want_report {
                        let r = s.route(req).await.map_err(|e| e.to_string())?;
                        return Ok(line(&r));
                    }
                    let rep = s.report(req).await.map_err(|e| e.to_string())?;
                    let mut out = vec![line(&rep.route)];
                    for c in rep.chokepoints.iter().take(15) {
                        let name = if c.name.is_empty() { "unnamed" } else { c.name.as_str() };
                        let fb = match (&c.fallback, c.fallback_checked) {
                            (Some(f), _) => format!(
                                "way around: +{} km, +{}",
                                (f.extra_m.max(0) + 500) / 1000,
                                duration(f.extra_s.max(0) as u64)
                            ),
                            (None, true) => "no way around".into(),
                            (None, false) => "way around not checked".into(),
                        };
                        out.push(format!(
                            "- {} {name} ({:.4}, {:.4}), {} m; {fb}",
                            c.kind, c.lat, c.lon, c.length_m
                        ));
                    }
                    if rep.chokepoints.len() > 15 {
                        out.push(format!("… {} more chokepoints", rep.chokepoints.len() - 15));
                    }
                    Ok(out.join("\n"))
                })
            },
        )
        .tool(
            "route_report",
            "Review facts of a car route (same points and settings as route): totals with people-km (length weighted by closeness to towns and villages), km by road class, towns of 2 000+ whose centre the route enters, and the stretches that break or strain the settings (\"people strong\", \"primary strong\") with km from the start and [lon, lat] ends. Use it to compare candidate routes.",
            json!({"type": "object", "required": ["points"], "properties": {
                "points": {"type": "array", "description": "Each point is [lon, lat] or a place name.", "items": {}, "minItems": 2, "maxItems": crate::route::MAX_POINTS},
                "settings": {"type": "object"}}}),
            true,
            move |args| {
                let s = s12.clone();
                Box::pin(async move {
                    // Hidden flag (not in the schema): the core asks for JSON.
                    let want_json = args["json"].as_bool().unwrap_or(false);
                    let req: crate::RouteRequest =
                        serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))?;
                    let (_, a) = s.report_and_analysis(req).await.map_err(|e| e.to_string())?;
                    if want_json {
                        return serde_json::to_string(&a).map_err(|e| e.to_string());
                    }
                    Ok(analysis_text(&a))
                })
            },
        )
        .tool(
            "route_alternatives",
            "Detour candidates for a car route (same points and settings as route): for the stretches that break the settings, the route with one via point 5 or 10 km to the side. Each candidate: label, points and totals (km, min, people-km, violations).",
            json!({"type": "object", "required": ["points"], "properties": {
                "points": {"type": "array", "items": {}, "minItems": 2, "maxItems": crate::route::MAX_POINTS},
                "settings": {"type": "object"}}}),
            true,
            move |args| {
                let s = s13.clone();
                Box::pin(async move {
                    let want_json = args["json"].as_bool().unwrap_or(false);
                    let req: crate::RouteRequest =
                        serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))?;
                    let c = s.alternatives(req).await.map_err(|e| e.to_string())?;
                    if want_json {
                        return serde_json::to_string(&json!({"candidates": c})).map_err(|e| e.to_string());
                    }
                    if c.is_empty() {
                        return Ok("No candidates: the route breaks no setting, or no detour routes.".into());
                    }
                    Ok(c.iter()
                        .enumerate()
                        .map(|(i, k)| {
                            let t = &k.analysis.totals;
                            format!(
                                "{}. {}: {:.1} km, {:.0} min, people-km {:.1}, violations {:.1} km",
                                i + 1, k.label, t.length_km, t.time_min, t.people_km, t.violation_km
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n"))
                })
            },
        )
        .tool(
            "find_place",
            "Find a town or village by name in any language (no diacritics needed). Returns name, kind, population and [lon, lat].",
            json!({"type": "object", "required": ["query"], "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 20}}}),
            true,
            move |args| {
                let s = s9.clone();
                Box::pin(async move {
                    let q = args["query"].as_str().ok_or("query is required")?;
                    let limit = args["limit"].as_u64().unwrap_or(5) as usize;
                    let hits = s.find_place(q, limit.min(20)).map_err(|e| e.to_string())?;
                    if hits.is_empty() {
                        return Ok(format!("No place matches \"{q}\"."));
                    }
                    Ok(hits
                        .iter()
                        .map(|h| format!("{} ({}, {}) at [{:.4}, {:.4}]", h.name, h.kind, h.population, h.lon, h.lat))
                        .collect::<Vec<_>>()
                        .join("\n"))
                })
            },
        )
        .tool(
            "sea_check",
            "Check a sea route leg by leg for a boat. Points are [lon, lat] or sea place names (marina, anchorage, harbour, light). Gives course (true and magnetic), distance in NM, time, least depth with its source, and warnings: land, shallow, hazards (rocks, wrecks), no depth data, coarse data. Status per leg: OK, WARN, DANGER.",
            json!({"type": "object", "required": ["points", "draft_m"], "properties": {
                "points": {"type": "array", "items": {}, "minItems": 2, "maxItems": crate::route::MAX_POINTS},
                "draft_m": {"type": "number", "description": "Boat draft in metres."},
                "profile": {"type": "string", "enum": ["beginner", "experienced", "custom"], "description": "Default margins: beginner 1.0 m under keel and hazards within 200 m; experienced 0.5 m and 50 m."},
                "speed_kn": {"type": "number"}, "margin_m": {"type": "number"}, "hazard_m": {"type": "number"}}}),
            true,
            move |args| {
                let s = s10.clone();
                Box::pin(async move {
                    let req: crate::SeaCheckRequest =
                        serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}"))?;
                    let r = s.sea_check(req).await.map_err(|e| e.to_string())?;
                    Ok(sea_text(&r))
                })
            },
        )
        .tool(
            "sea_places",
            "Find sea places: marinas, anchorages, harbours, lights, buoys, rocks. By name (`query`, no diacritics needed) or near [lon, lat] (`near`, 10 km). Optional `kind`.",
            json!({"type": "object", "properties": {
                "query": {"type": "string"},
                "near": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                "kind": {"type": "string", "enum": ["light", "buoy", "beacon", "harbour", "marina", "anchorage", "rock", "wreck", "obstruction", "shoal", "other"]},
                "limit": {"type": "integer", "minimum": 1, "maximum": 20}}}),
            true,
            move |args| {
                let s = s11.clone();
                Box::pin(async move {
                    let near = args["near"].as_array().and_then(|a| Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?]));
                    let kind = match args.get("kind") {
                        Some(k) if !k.is_null() => Some(serde_json::from_value(k.clone()).map_err(|e| format!("bad kind: {e}"))?),
                        _ => None,
                    };
                    let limit = args["limit"].as_u64().unwrap_or(10).min(20) as usize;
                    let hits = s
                        .sea_places(args["query"].as_str(), near, kind, limit)
                        .map_err(|e| e.to_string())?;
                    if hits.is_empty() {
                        return Ok("No sea place matches.".to_string());
                    }
                    Ok(hits
                        .iter()
                        .map(|o| {
                            let kind = serde_json::to_value(o.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
                            let light = o.light.as_deref().map(|l| format!(", {l}")).unwrap_or_default();
                            format!("{} ({kind}{light}) at [{:.4}, {:.4}]", o.name.as_deref().unwrap_or("unnamed"), o.lon, o.lat)
                        })
                        .collect::<Vec<_>>()
                        .join("\n"))
                })
            },
        )
        .tool(
            "blockages",
            "List road blockages (places where roads cannot be used): id, label, radius, position.",
            json!({"type": "object", "properties": {}}),
            true,
            move |_| {
                let s = s6.clone();
                Box::pin(async move {
                    let list = s.blockages();
                    if list.is_empty() {
                        return Ok("No blockages.".to_string());
                    }
                    Ok(list
                        .iter()
                        .map(|b| format!("{} — {}, {} m at ({:.5}, {:.5})", b.id, b.label, b.radius_m, b.lat, b.lon))
                        .collect::<Vec<_>>()
                        .join("\n"))
                })
            },
        )
        .tool(
            "block_add",
            "Add a blockage: roads within radius_m (100–5000) of lat/lon are not used by routes. Needs a human confirmation.",
            json!({"type": "object", "required": ["lat", "lon", "radius_m"], "properties": {
                "lat": {"type": "number"}, "lon": {"type": "number"},
                "radius_m": {"type": "integer", "minimum": 100, "maximum": 5000},
                "label": {"type": "string", "maxLength": 80}}}),
            false,
            move |args| {
                let s = s7.clone();
                Box::pin(async move {
                    let b = crate::blockages::Blockage {
                        id: String::new(),
                        lat: args["lat"].as_f64().ok_or("lat is required")?,
                        lon: args["lon"].as_f64().ok_or("lon is required")?,
                        radius_m: args["radius_m"].as_u64().ok_or("radius_m is required")? as u32,
                        label: args["label"].as_str().unwrap_or("").to_string(),
                    };
                    let b = s.add_blockage(b).map_err(|e| e.to_string())?;
                    Ok(format!("Blockage {} added.", b.id))
                })
            },
        )
        .tool(
            "block_remove",
            "Remove a blockage by id. Needs a human confirmation.",
            json!({"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}}),
            false,
            move |args| {
                let s = s8.clone();
                Box::pin(async move {
                    let id = args["id"].as_str().ok_or("id is required")?;
                    match s.remove_blockage(id).map_err(|e| e.to_string())? {
                        true => Ok(format!("Blockage {id} removed.")),
                        false => Err(format!("no blockage {id}")),
                    }
                })
            },
        )
        .router()
}

/// A sea check as short text: one line per leg, then its warnings.
fn sea_text(r: &crate::SeaCheck) -> String {
    use crate::sea::check::{Status, WarnKind};
    let mut out = Vec::new();
    for (i, l) in r.legs.iter().enumerate() {
        let mins = l.time_min.round() as u64;
        let least = match &l.least_depth {
            Some((d, _, src)) => format!("least {d:.1} m ({src})"),
            None => "least: no depth data".to_string(),
        };
        let status = match l.status {
            Status::Ok => "OK",
            Status::Warn => "WARN",
            Status::Danger => "DANGER",
        };
        out.push(format!(
            "{}→{} {:05.1}°T/{:05.1}°M {:.1} NM {}h{:02} {least} — {status}",
            i + 1,
            i + 2,
            l.course_true,
            l.course_mag,
            l.dist_nm,
            mins / 60,
            mins % 60
        ));
        for w in l.warnings.iter().take(10) {
            let what = match w.kind {
                WarnKind::Land => "land (leg crosses the coastline)".to_string(),
                WarnKind::Shallow => "shallow".to_string(),
                WarnKind::Hazard(k) => format!(
                    "{} {:.0} m off the leg",
                    serde_json::to_value(k)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    w.dist_m
                ),
                WarnKind::NoData => "no depth data".to_string(),
                WarnKind::Coarse => "coarse depth data".to_string(),
            };
            out.push(format!(
                "  ! {what} at ({:.4}, {:.4}) — {}: {}",
                w.lat, w.lon, w.source, w.accuracy
            ));
        }
        if l.warnings.len() > 10 {
            out.push(format!("  … {} more warnings", l.warnings.len() - 10));
        }
    }
    out.push(format!("Sources: {}", r.sources.join("; ")));
    out.join("\n")
}

/// `3 h 35 min`, `25 min`.
fn duration(s: u64) -> String {
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    } else {
        format!("{} min", (s / 60).max(1))
    }
}

fn regions(s: &AppState, query: Option<&str>) -> String {
    let cat = s.catalog();
    if cat.is_empty() {
        return "No catalog yet: open Maps and press \"Update catalog\".".into();
    }
    let sel = Selection::load(&s.cfg.dir).unwrap_or_default();
    let snap = s.jobs.snapshot();
    let status = |id: &str| {
        snap.regions
            .iter()
            .find(|r| r.id == id)
            .map(|r| format!("{:?}", r.status).to_lowercase())
    };
    let q = query.map(|q| q.to_lowercase());
    let mut lines: Vec<String> = cat
        .iter()
        .filter(|r| match &q {
            Some(q) => r.id.contains(q.as_str()) || r.name.to_lowercase().contains(q.as_str()),
            None => sel.regions.contains(&r.id) || status(&r.id).is_some(),
        })
        .map(|r| {
            let mut l = format!("{} — {}", r.id, r.name);
            if sel.regions.contains(&r.id) {
                l.push_str(" [selected]");
            }
            if let Some(st) = status(&r.id) {
                l.push_str(&format!(" ({st})"));
            }
            l
        })
        .collect();
    let total = lines.len();
    lines.truncate(MAX_LINES - 1);
    if total > lines.len() {
        lines.push(format!("… {} more; narrow the query.", total - lines.len()));
    }
    if lines.is_empty() {
        return match q {
            Some(_) => "No region matches.".into(),
            None => format!(
                "{} regions in the catalog, none selected. Search with `query`.",
                cat.len()
            ),
        };
    }
    lines.join("\n")
}

fn job_line(s: &AppState) -> String {
    let snap = s.jobs.snapshot();
    let p = &snap.progress;
    let state = match &snap.state {
        JobState::Idle => "idle".to_string(),
        JobState::Running => "running".into(),
        JobState::Interrupted => "interrupted (resume on the Maps page)".into(),
        JobState::Done => "done".into(),
        JobState::Failed(r) => format!("failed: {r}"),
    };
    let eta = match (&snap.state, p.eta_secs) {
        (JobState::Running, Some(e)) => format!(", about {e} s left"),
        _ => String::new(),
    };
    let wait = match snap.waiting.as_deref() {
        Some("fetch_offline") => "; waiting: the download service is offline",
        Some("queue") => "; waiting in the download queue",
        _ => "",
    };
    format!(
        "{state}; regions {}/{}; {:.0} %{eta}{wait}",
        p.regions_done, p.regions_total, p.percent
    )
}

/// At most this many bytes of `route_report` text.
const REPORT_TEXT_MAX: usize = 4096;

/// Short text of a route analysis for a model.
pub fn analysis_text(a: &crate::route::Analysis) -> String {
    let t = &a.totals;
    let classes: Vec<String> = t
        .km_by_class
        .iter()
        .map(|(c, km)| format!("{c} {km:.1}"))
        .collect();
    let chokes: Vec<String> = t
        .chokepoints
        .iter()
        .map(|(k, n)| format!("{k} {n}"))
        .collect();
    let mut out = vec![format!(
        "Route: {:.1} km, {:.0} min, people-km {:.1}, violations {} ({:.1} km). Km by class: {}. Chokepoints: {}.",
        t.length_km,
        t.time_min,
        t.people_km,
        t.violations,
        t.violation_km,
        classes.join(", "),
        if chokes.is_empty() { "none".to_string() } else { chokes.join(", ") }
    )];
    if !a.towns.is_empty() {
        let towns: Vec<String> = a
            .towns
            .iter()
            .map(|h| format!("{} ({}) {:.1} km inside", h.name, h.population, h.km_inside))
            .collect();
        out.push(format!("Towns entered: {}.", towns.join("; ")));
    }
    let bad: Vec<&crate::route::Stretch> = a
        .stretches
        .iter()
        .filter(|s| !s.violates.is_empty())
        .collect();
    let mut used: usize = out.iter().map(|l| l.len() + 1).sum();
    for (i, st) in bad.iter().enumerate() {
        let line = format!(
            "- km {:.1}–{:.1} {}, people-km {:.1}: {} [{:.4}, {:.4}] → [{:.4}, {:.4}]",
            st.from_km,
            st.to_km,
            st.class,
            st.people_km,
            st.violates.join(", "),
            st.start[0],
            st.start[1],
            st.end[0],
            st.end[1]
        );
        if used + line.len() + 1 > REPORT_TEXT_MAX - 40 {
            out.push(format!("… {} more", bad.len() - i));
            break;
        }
        used += line.len() + 1;
        out.push(line);
    }
    out.join("\n")
}
