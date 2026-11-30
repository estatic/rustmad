# Maps 2a — first route — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** With the "Routing" layer the maps component downloads the regions' PBF, builds a compressed car graph with a CCH, and answers routes with per-request settings in the UI and over MCP.

**Architecture:** New modules in `rustmad-maps`: `pbf` (download, resume, md5), `graph` (build from an abstract element stream — testable — plus a thin `osmpbf` adapter; storage), `route` (settings → weights, metric cache, snap, query, GeoJSON). The download job gains phases `tiles → pbf → graph`.

**Tech Stack:** `osmpbf` 0.3, `cch` 0.3, `rstar` 0.12, existing `rustmad-maps` crates; `md-5` for the checksum.

**Spec:** `docs/superpowers/specs/2026-11-30-maps-design.md` §10; spike `docs/maps-spike-cch.md`.

## Global Constraints

- Downloads only after confirm; Geofabrik links only (`catalog` already checks the prefix).
- Progress for every phase (job snapshot `phase`, percent, ETA) — the Status page shows it.
- Graph build runs in `spawn_blocking`; the HTTP service stays responsive.
- Route settings levels: `allow` ×1, `little` ×2, `strong` ×5, `forbid` ∞ (`cch::INF_WEIGHT`).
- Default speeds km/h: motorway 110, trunk 90, primary 70, secondary 60, tertiary 50, unclassified/residential 40, living_street/service 20, track 15, ferry 20; `*_link` like the parent class −20.
- After every task: fmt, clippy `-D warnings`, `cargo test --workspace`.

## Review Focus

1. A point far from any road (sea, > 5 km) → 400 "no road near point N", not a panic.
2. Unreachable pair (island, everything forbidden) → 404 "no route", not 500.
3. Graph files missing or from an older format → routing "not ready", tiles keep working.
4. PBF md5 mismatch → region failed, file removed, job `failed` with the reason.

---

### Task 1: Graph builder from an element stream
**Files:** `src/graph.rs`; test `tests/graph.rs`.
**Produces:** `pub enum Elem { Node { id: i64, lat: f64, lon: f64 }, Way { id: i64, refs: Vec<i64>, tags: Vec<(String,String)> } }`; `pub struct RoadGraph { node_lat: Vec<f32>, node_lon: Vec<f32>, first_out: Vec<u32>, head: Vec<u32>, arc_len_m: Vec<u32>, arc_class: Vec<u8>, arc_flags: Vec<u8>, arc_speed: Vec<u8>, arc_geom_first: Vec<u32>, geom_lat: Vec<f32>, geom_lon: Vec<f32> }`; `pub fn build(ways: impl FnMut(&mut dyn FnMut(Elem)), nodes: impl FnMut(&mut dyn FnMut(Elem)), progress: &dyn Fn(f32)) -> RoadGraph` (two passes); constants `CLASS_*`, `FLAG_BRIDGE|TUNNEL|FERRY|TRACK`.
- [ ] Tests: `chain_compressed_to_junctions` (a 5-node way crossed by one way in the middle → 3 graph nodes on it); `oneway_and_reverse` (`oneway=-1`); `access_private_dropped`; `ferry_kept_with_flag`; `two_regions_share_border_node` (same node id in two streams → one node).
- [ ] FAIL → implement → PASS → commit.

### Task 2: Graph storage and PBF adapter
**Files:** `src/graph.rs` (`save(dir)`, `load(dir) -> Result<RoadGraph>`, format version 1, little-endian arrays + `graph.json` meta), `src/pbf.rs` (`read_pbf(paths, progress)` via `osmpbf::ElementReader`, progress by bytes read).
- [ ] Tests: `save_load_roundtrip`, `old_or_broken_format_is_not_ready`; manual: Monaco PBF → node/arc counts in the ledger.
- [ ] FAIL → implement → PASS → commit.

### Task 3: Router — settings, weights, snap, query
**Files:** `src/route.rs`; test `tests/route.rs` (small synthetic graph through Task 1).
**Produces:** `pub struct Settings { motorway, trunk, primary, ferry, tunnel, bridge, track: Level }` (`Level::{Allow,Little,Strong,Forbid}`, serde lowercase, default Allow); `pub struct Router` (`new(RoadGraph)` builds order → CCH; `route(&self, points: &[[f64;2]], s: &Settings) -> Result<Route, RouteError>`); `pub struct Route { geometry: Vec<[f64;2]>, length_m: u64, time_s: u64, bridges: u32, tunnels: u32, ferries: u32 }`; `RouteError::{NoRoadNear(usize), NoRoute, NotReady}`.
- [ ] Tests: `shortest_by_time`, `forbid_motorway_takes_other_road`, `strong_bridge_prefers_detour_when_close`, `via_point_order_kept`, `far_point_rejected`, `unreachable_no_route`, `metric_cached_per_settings`.
- [ ] FAIL → implement → PASS → commit.

### Task 4: PBF download in the job; phases and progress
**Files:** `src/pbf.rs` (`download(region, dir, progress) -> Result<PathBuf>`: Range resume, `.md5`), `src/job.rs` (`Selection.routing`; phases `tiles|pbf|graph`; after success build graph in `spawn_blocking`, then hot-swap the router), `src/selection.rs` (`routing: bool`, serde default false), `src/lib.rs` (`AppState.router: RwLock<Option<Arc<Router>>>`, load on start).
- [ ] Tests (local axum server serving a fake PBF + `.md5`): `pbf_resumes_with_range`, `md5_mismatch_fails_job`, `routing_off_skips_pbf`, `snapshot_has_phase`.
- [ ] FAIL → implement → PASS → commit.

### Task 5: API and MCP
**Files:** `src/http.rs` (`POST /api/route` → `{geometry (GeoJSON LineString), length_m, time_s, bridges, tunnels, ferries}`; 400/404/503 by `RouteError`), `src/mcp.rs` (`route`, read only), `agent/zeroclaw.toml` (`rustmad__maps_route`, `rustmad_ops__maps_route`).
- [ ] Tests: `route_api_errors_map_to_codes`, `route_api_returns_geojson`, `mcp_route_is_read_only_and_short`.
- [ ] FAIL → implement → PASS → commit.

### Task 6: UI
**Files:** `src/ui.rs`, `static/maps.js`, `static/maps.css`, locales.
- [ ] Routing check box in the selection; map click adds a point (numbered markers), "Clear"; settings selects; route line + length/time; "Routing is not ready" note.
- [ ] Test: fragment has `maps-routing`, `maps-route-settings`; manual check in the browser on Monaco/Liechtenstein.
- [ ] Commit.

### Task 7: Docs and real-data check
- [ ] README/ROADMAP/install (graph build RAM and time), ru copies; Croatia build time and RSS with compression in the ledger. Commit.
