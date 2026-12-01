# Maps 2b step 1 — graph v2, blockages, chokepoint report — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Routes avoid user blockages; on request a route report lists chokepoints with fallback crossings.

**Architecture:** Graph format 2 adds names, border/toll flags and places. `blockages` module stores the list; `Router` keeps a blocked-arc mask (version in the metric cache key). `Router::report` finds chokepoint runs and re-routes with each forbidden.

**Spec:** `docs/superpowers/specs/2026-11-30-maps-design.md` §11.

## Global Constraints
- Blockage radius 100…5000 m; at most 200 blockages; labels ≤ 80 chars.
- Report: fallbacks for at most 10 chokepoints; bridge runs ≥ 150 m.
- Writes from the agent only through pending actions (no `readOnlyHint`).
- After every task: fmt, clippy `-D warnings`, `cargo test --workspace`; commit only on exit 0.

## Review Focus
1. Blockage over the start or finish point → 404 "no route" with the blockage named, not a panic.
2. Graph format 1 on disk → routing "not ready"; tiles work.
3. Report on a route without chokepoints → empty list, 200.

### Task 1: Graph v2 (names, node flags, places)
`Elem::Node` gains `tags`; `RoadGraph` gains `arc_name: Vec<u32>`, `names: Vec<String>` (0 = none), `places: Vec<Place { lat, lon, name, population, kind }>`, flags `FLAG_BORDER`, `FLAG_TOLL`; `FORMAT_VERSION = 2` (`names.txt`, `arc_name.bin`, `places.json`); PBF adapter passes node tags.
Tests: `names_kept_per_arc`, `border_and_toll_flag_their_arc`, `places_with_population_kept`, `format_1_is_not_ready`.

### Task 2: Blockages
`src/blockages.rs`: `Blockage { id, lat, lon, radius_m, label }`, `load/save(dir)`, `validate`; `Router::set_blockages(&[Blockage])` (scan geometry points; blocked mask; version bump clears the metric cache); `RouteError::NoRoute` message names blockages near the end points.
Tests: `blocked_road_detours`, `blockage_on_finish_no_route`, `limits_validated`, `cache_cleared_on_change`.

### Task 3: Chokepoint report
`Router::report(points, settings) -> Report { route, chokepoints: Vec<Chokepoint { kind, name, lat, lon, length_m, fallback: Option<Fallback { extra_m, extra_s }> }> }`.
Tests: `report_lists_bridge_and_tunnel_in_order`, `fallback_extra_length`, `no_way_around_is_none`, `no_chokepoints_empty`.

### Task 4: API, MCP, UI
`GET/POST /api/blockages`, `DELETE /api/blockages/{id}`, `POST /api/route/report`; MCP `blockages` (read), `block_add`, `block_remove` (write), `route` gains `report: bool`; UI: right click → radius select + label → add; list with delete; "Report" button → panel; locales en/ru; ZeroClaw template.
Tests: API codes, MCP hints, fragment ids.

### Task 5: Docs and real check (Croatia: block a bridge on the A1, see the detour; report).
