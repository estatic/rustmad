# Maps 2c — route panel, downloads dialog, people layer — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The route is built in the main window from an editable list of points with a "Build" button; downloads move to a modal dialog; a "People" layer shows the zones around populated places.

**Architecture:** Two small API changes in `rustmad-maps` (error field `point`, `GET /api/people`), a new page fragment in `ui.rs` (dialog + route panel), and the page script `static/maps.js` reworked around a `points` list of `{lon, lat, name}`.

**Tech Stack:** Rust (axum, rstar), plain JS module + MapLibre GL (local), HTML `<dialog>`.

**Spec:** `docs/superpowers/specs/2026-11-30-maps-design.md` §12 (Part 2c).

## Global Constraints

- No inline scripts (CSP `script-src 'self'`): the fragment keeps only `<script type="module" src="/c/maps/static/maps.js">`.
- All UI texts in `crates/rustmad-maps/locales/en.toml` and `ru.toml`; English is the default.
- English code comments; TDD for Rust; `cargo clippy -p rustmad-maps --all-targets -- -D warnings` clean.
- Branch `maps-3`, local only (no push).
- Zone radius = `route::zone_radius_m(population)` (same circles as the "avoid people" setting).
- At most 5000 zones per `/api/people` answer, largest population first.
- No-road distance in the message: `route::MAX_SNAP_M` (5 km).

## Review Focus

- A bbox across the antimeridian or with west > east → 400, not a panic or empty silent answer (test in Task 1).
- `/api/people` before the routing graph is built → 503 like `/api/route` (test in Task 1).
- Removing the last point / removing a point while a route is shown → the line becomes out of date, never a stale line that looks current (Task 3, manual check list).
- Esc and the dialog's close button both close the regions dialog; a download running in the background keeps its progress bar when the dialog is reopened (Task 3, manual check list).
- Old text keys still used by `print.js` (`print_no_route` and others) stay in the catalogs (test in Task 2: every key the fragment uses exists in both catalogs).

---

### Task 1: API — error point index, people zones

**Files:**
- Modify: `crates/rustmad-maps/src/http.rs` (`route_error`, new route `/api/people`, handler `api_people`)
- Modify: `crates/rustmad-maps/src/route.rs` (new `Router::people_in(&self, bbox: [f64; 4], limit: usize) -> Vec<PeopleZone>`, struct `PeopleZone`)
- Test: `crates/rustmad-maps/tests/route_api.rs`

**Interfaces:**
- Produces: error JSON for `NoRoadNear(i)` = `{"error": "...", "point": i}` (0-based); other errors unchanged.
- Produces: `GET /api/people?bbox=w,s,e,n` → 200 `[{"lon", "lat", "radius_m", "name", "population"}]`; 400 on a bad bbox; 503 when routing is not ready.
- Produces: `#[derive(Serialize)] pub struct PeopleZone { pub lon: f64, pub lat: f64, pub radius_m: f64, pub name: String, pub population: u64 }`.

- [ ] **Step 1: Write the failing tests** in `tests/route_api.rs` (use the existing `serve`, `with_router`, `small_graph`; add places to `small_graph` if it has none — two places with population 1 000 and 100 000 inside the graph box):

```rust
#[tokio::test]
async fn route_error_names_the_point() {
    // far second point → 400 with "point": 1
    // assert_eq!(v["point"], json!(1));
}

#[tokio::test]
async fn people_zones_in_bbox() {
    // GET /api/people?bbox=<box around the graph> → 200, 2 items,
    // first has the larger population, radius_m == zone_radius_m(population).
    // bbox that excludes both → [].
}

#[tokio::test]
async fn people_bad_bbox_and_not_ready() {
    // bbox=1,2,3 → 400; bbox=20,40,10,50 (west > east) → 400; bbox=a,b,c,d → 400
    // without with_router → 503
}
```

- [ ] **Step 2: Run** `cargo test -p rustmad-maps --test route_api` — Expected: the three new tests FAIL.
- [ ] **Step 3: Implement.** `route_error` adds `"point"` for `NoRoadNear`. `people_in` filters `graph().places` with `population > 0` by bbox (plain scan is fine: places are thousands), sorts by population descending, truncates to `limit`. Handler parses `bbox` (4 finite numbers, `w < e`, `s < n`, lat in −90…90, lon in −180…180), calls `people_in(bbox, 5000)` on `spawn_blocking`.
- [ ] **Step 4: Run** `cargo test -p rustmad-maps` — Expected: all PASS.
- [ ] **Step 5: Commit** `feat(maps): /api/people zones and the point index in a no-road error`.

### Task 2: Page fragment — regions dialog, route panel, layers

**Files:**
- Modify: `crates/rustmad-maps/src/ui.rs` (`page`)
- Modify: `crates/rustmad-maps/locales/en.toml`, `ru.toml`
- Modify: `crates/rustmad-maps/static/maps.css`
- Test: `crates/rustmad-maps/tests/ui.rs`

**Interfaces:**
- Produces element ids used by Task 3: `maps-regions-open` (button), `maps-regions-dialog` (`<dialog>`), `maps-regions-close`; all existing download ids (`maps-refresh`, `maps-note`, `maps-tree`, `maps-zoom`, `maps-routing`, `maps-estimate`, `maps-download`, `maps-resume`, `maps-progress`) move inside the dialog unchanged; `maps-points` (`<ol>`), `maps-route-build`, `maps-route-clear`, `maps-route-info`; `<details>` sections for report, articles, print, blockages (their inner ids unchanged); `maps-layer-people` (checkbox).
- Produces new text keys (en / ru): `regions_open` "Regions" / "Регионы", `close` "Close" / "Закрыть", `route_build` "Build" / "Построить", `route_stale` "out of date — press Build" / "устарел — нажмите «Построить»", `point_up` "Up" / "Выше", `point_down` "Down" / "Ниже", `point_remove` "Remove" / "Удалить", `point_far` "Point {n} is outside the downloaded regions (no road within 5 km)." / "Точка {n} вне скачанных регионов (нет дороги ближе 5 км).", `points_none` "No points yet: click the map or search a place." / "Точек нет: кликните по карте или найдите место.", `layers` "Layers" / "Слои", `layer_people` "People (zones around towns)" / "Люди (зоны вокруг населённых мест)", `sec_report` "Chokepoints" / "Узкие места", `sec_articles` "Library articles" / "Статьи библиотеки", `sec_print` "Print" / "Печать". Change `route_hint` to "Click the map or search a place to add points, then press Build." / "Добавьте точки кликом по карте или поиском, потом нажмите «Построить»."

- [ ] **Step 1: Write the failing tests** in `tests/ui.rs`:

```rust
#[tokio::test]
async fn fragment_has_regions_dialog_and_route_panel() {
    // html contains `<dialog id="maps-regions-dialog"`, the dialog contains id="maps-tree"
    // and id="maps-download" (index of both > index of the dialog, < index of "</dialog>");
    // id="maps-regions-open", id="maps-route-build", id="maps-points", id="maps-layer-people";
    // the route panel is outside the dialog (index of maps-route-build > index of "</dialog>").
}

#[tokio::test]
async fn catalogs_have_the_same_keys() {
    // texts("en").keys() == keys of ru.toml parsed alone (every en key translated, no extra ru key)
}
```

- [ ] **Step 2: Run** `cargo test -p rustmad-maps --test ui` — Expected: FAIL.
- [ ] **Step 3: Implement** the fragment with the layout of spec §12; the dialog uses `class="maps-dialog"`; CSS: dialog max width 40rem, scrollable body; `#maps-points li` row with name and three small buttons; `.maps-stale` dims the result line.
- [ ] **Step 4: Run** `cargo test -p rustmad-maps` — Expected: PASS.
- [ ] **Step 5: Commit** `feat(maps): regions dialog and route panel markup`.

### Task 3: Page script — points list, Build, stale state, dialog, people layer

**Files:**
- Modify: `crates/rustmad-maps/static/maps.js`

**Interfaces:**
- Consumes: ids and text keys of Task 2; `/api/people` and the `point` error field of Task 1.
- State: `points: Array<{lon, lat, name}>`; `built: boolean` (a drawn route matches the points and settings).

- [ ] **Step 1: Implement.**
  - Dialog: `maps-regions-open` → `showModal()`; `maps-regions-close` → `close()`; Esc is native. The progress code stays as is (it updates elements inside the dialog).
  - `renderPoints()` redraws `maps-points` (name or `lat, lon` to 4 decimals) with ↑ ↓ ✕ buttons and rebuilds the markers (`draggable: true`, number label); `dragend` updates that point (name becomes coordinates) and calls `stale()`.
  - `addPoint(lngLat, name)` / remove / move → `renderPoints(); stale();` — no automatic route.
  - `stale()`: if a route is drawn, set the line opacity to 0.3 and append `T.route_stale` to the result line; settings `change` and blockage add/remove also call it.
  - `maps-route-build` → `route()`; success sets full opacity. Error 400 with `point` → `T.point_far.replace("{n}", point + 1)`.
  - `maps-route-clear` → empty list, clear line, articles and report.
  - Print and report use `points.map(p => [p.lon, p.lat])`.
  - People layer: checkbox on → `GET /api/people?bbox=` of `map.getBounds()` (rounded to 3 decimals), redraw on `moveend` while on; circles as in `circle()`; `fill-opacity` by population (interpolate 1 000 → 0.08, 1 000 000 → 0.3); fill `#ff9933`; off → remove the data. 503 → note in the route info line.
- [ ] **Step 2: Check syntax** `node --check crates/rustmad-maps/static/maps.js` — Expected: no output.
- [ ] **Step 3: Run** `cargo test -p rustmad-maps` (the script is embedded) — Expected: PASS.
- [ ] **Step 4: Commit** `feat(maps): route panel with editable points, Build button, people layer`.

### Task 4: Live check and docs

**Files:**
- Modify: `ROADMAP.md` (2c ✅; 1b: relief and imagery deferred — need a lighter source; README if it describes the map page)
- Modify: `docs/ru/…` copies where the English text changed

- [ ] **Step 1:** Rebuild the maps image in `~/rustmad-navtest` (`docker compose build maps && docker compose up -d maps`).
- [ ] **Step 2:** Check over HTTP through the core with a browser session cookie, or ask the user to check in the browser: Zagreb → Karlovac → Split; remove the middle point; reorder; drag a marker; Build; a click in Poland → "Point 2 is outside…"; People layer on and off; Regions dialog opens, Esc closes, progress stays.
- [ ] **Step 3:** Workspace tests + clippy; update ROADMAP; commit `docs(roadmap): maps part 2c`.
