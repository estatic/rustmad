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
then `maps_download`; both need a human confirmation. Region ids come from `maps_regions`.";

pub fn router(state: Arc<AppState>) -> axum::Router {
    let s1 = state.clone();
    let s2 = state.clone();
    let s3 = state.clone();
    let s4 = state.clone();
    let s5 = state.clone();
    let s6 = state.clone();
    let s7 = state.clone();
    let s8 = state.clone();
    let s9 = state;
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
