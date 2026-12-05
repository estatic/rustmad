# rustmad maps — offline maps and navigation (design)

Date: 2026-11-30. Status: approved by the user 2026-11-30.
Based on the internal design of 2026-11-19 (approved), revised for the component contract,
for all three deployment modes and for publication. "**Claude's call**" marks a choice the
user did not make; it can be challenged.

## 1. Intent

rustmad is an offline knowledge base. Maps extend it to **offline navigation**: plan a
route at home while the internet is still there, then use the map, the route and the
assistant with no network and no GPS.

Success:
- At home, the user picks regions, downloads maps, builds and prints a route with fallbacks.
- On the road, a laptop with no network re-routes around new blockages (a closed tunnel,
  a broken bridge) and tells the user about places on the way, using Wikipedia from ZIM.

## 2. Goals (whole maps track)

- A "Maps" tab (land) and a "Sea" tab in the rustmad UI.
- Download by the user's choice: a **region tree** (continent → country → region),
  **layers** and a **zoom range** per layer; a size estimate before download; download only
  after confirmation.
- Land layers: base map (needed for routing), relief and heights, population, satellite
  imagery — each optional.
- Map navigation (zoom, pan, place search) and routes with waypoints and alternatives.
- Route settings: avoid trunk roads, motorways, major roads; use tracks; avoid ferries;
  **avoid people**; avoid chokepoints (bridges, tunnels, dams, border and toll points).
- Blockages: a point or a road section marked "impassable" → a new route around it.
- Route report: chokepoints that cannot be avoided, with fallback crossings.
- Print: route sheets (legs, distances, bearings, landmarks) and map pages with a grid.
- Sea: area tree; depths; ports, anchorages, lights and marks; hazard zones; routes by
  depth and draft.
- Dead reckoning on land and at sea; manual fix on a landmark; error circle.
- Assistant (ZeroClaw): builds routes, adds and removes waypoints, sets blockages, tells
  about places on the route from Wikipedia (ZIM).
- Link between map objects and Wikipedia articles.
- **Progress for every long task** (download, extract, graph build): done/total, percent,
  ETA — in the UI and in the job status the assistant reads.

## 3. Non-goals

- Online services at run time (traffic, live weather, online geocoder).
- Turn-by-turn voice navigation.
- Certified marine navigation (ECDIS, official S-57 charts).
- Tides (no free harmonic constants for whole areas) — later, if data appears.
- The dead-reckoning hardware itself — a separate project; here only the protocol and software.
- Radio (RTL-SDR, LoRa) — a separate component `rustmad-radio`, its own design.

## 4. Anti-goals (a failure even if it "works")

- Anything needs the internet after preparation.
- A heuristic (sea depth from GEBCO, hazard zones, "likely" places) is shown as exact fact.
  Every such layer and answer names its source and accuracy.
- A route silently passes a blockage or a chokepoint: each one is in the report.
- The agent changes user data (blockages, saved routes) without a human confirmation
  (same rule as `/mcp/ops`).
- A download starts without the user's confirmation.

## 5. Constraints

- **Component.** Maps are a separate component `rustmad-maps` under the
  [component contract](../../component-contract.md): own process, own container/jail/service,
  own config. The core holds no map code.
- **Same in every mode.** Docker Compose, local services and FreeBSD jails install and run
  the component the same way. Only the packaging differs (container, service unit, jail).
- **MQTT broker exists.** The user already runs a broker. The installer asks for its host,
  port, user and password and writes them into the core and component configs, in every
  mode. The installer does not create a broker. **Claude's call:** a missing broker answer
  means "no components" — the installer refuses to add `maps` and says why.
- **Light stack.** Rust is the base; Go is allowed; C++ only inside a Rust crate (built by
  `cargo build`); no Java. New tools need a maturity check (downloads, age, activity).
- Internet only during preparation. Each download only after explicit confirmation.
- UI without external CDNs: scripts, style, fonts, sprites are served by rustmad.
- Heavy steps (graph import, tile extraction) run on the server; a laptop gets ready files.
- Licences: OSM — ODbL (attribution); GEBCO, Copernicus DEM — free with attribution;
  GHSL — CC BY 4.0; Sentinel-2 cloudless (EOX) — CC BY-NC-SA 4.0 (non-commercial; marked in UI).
- Project rules: English code comments and docs (Russian copies in `docs/ru/`), UI texts in
  locale catalogs, TDD, every agent write goes through a pending action.

## 6. Approaches

### 6.1 Packaging and presence

| Option | Trade-off | Decision |
|---|---|---|
| **Component under contract v1, existing broker** | One contract in every mode; events give live progress over SSE. The installer needs MQTT questions in `rustmad-install`. | **chosen (user)** |
| New broker container in Docker / package in local mode | Extra service to run and secure. | rejected: the user already has a broker |
| Manifest over HTTP, no MQTT | No events → progress only by polling; two code paths. | rejected |
| Maps inside the core | — | rejected (user): maps are a component |

### 6.2 Tiles

| Option | Trade-off | Decision |
|---|---|---|
| **VersaTiles** (Rust CLI): cut a region by bounding box and zoom from the ready planet on `download.versatiles.org` (reads the remote file in ranges), write `.pmtiles` | No build, no Java, little CPU. Region is a box (with margin), not a border. FreeBSD build to be checked. | **chosen (user)** |
| Planetiler | Java | rejected |
| `elivagar`, `tippecanoe-rs` | too young | watch |
| tilemaker (C++) | separate C++ program | fallback |

Tiles are served by `rustmad-maps` itself from PMTiles (crate `pmtiles`) through the
contract `public` prefix. Client: MapLibre GL JS, all assets local.

### 6.3 Routing (part 2)

**Chosen (user):** own graph in Rust from Geofabrik PBF (`osmpbf`) + customizable contraction
hierarchies (`routingkit-cch` or pure-Rust `cch`, compared in a spike). Per-request weights in
seconds; blockages by partial metric update; "avoid people" as a soft density cost per edge.
Rejected: GraphHopper (Java), OSRM (blockages need minutes of re-weighting), Valhalla (heavy,
kept as fallback).

### 6.4 Geodata storage

**Chosen (user):** embedded in `rustmad-maps` — R-tree `rstar` + `geo` + files
(FlatGeobuf/JSON). No PostgreSQL/PostGIS, no extra service.

### 6.5 Sea routing (part 5)

**Claude's call:** A* on a grid from GEBCO depths and OSM land polygons for open sea; near the
coast — a "low accuracy, follow marks and pilot book" warning. Rivers — OSM waterway graph,
joined to the sea grid at estuaries.

## 7. Part 1a — land base map (first implementation)

### 7.1 Component `rustmad-maps`

- Crate `crates/rustmad-maps`, binary `rustmad-maps`, config `maps.toml`.
- Uses `rustmad-component`: presence (manifest, LWT, `online`), token layer, MCP skeleton.
- Manifest: `id = "maps"`, menu item "Maps" (key **`m`** — **Claude's call**), `ui.pages`,
  `ui.static`, `public` (tiles, style, fonts, sprites), `mcp.path`.
- Paths (through the core): pages `/c/maps/…`, API `/c/maps/api/…` (core checks access),
  tiles and assets `/c/maps/public/…` (open).
- Listens on `listen` from config (default `0.0.0.0:8096`); all `/api/*` and MCP need the
  component token (constant-time compare); `/health` is open.
- Process runner shared with the core: crate `rustmad-proc` (process group, timeout, kill),
  moved out of `rustmad-core/src/transcribe.rs` without behaviour change.

### 7.2 Region tree

- Source: Geofabrik index (`index-v1.json`, with geometry → bounding box per region).
  Downloaded by "Update catalog", stored locally.
- UI: tree with check boxes; a parent selects its children.
- Regions whose links are not on `https://download.geofabrik.de/` or that have no bounding
  box are rejected.

### 7.3 Selection, estimate, download

- The user picks regions and the max zoom (10…14, default 14).
- Estimate before download: size per region from a ratio table measured in the spike
  (tile size per area and zoom). Free disk space is checked: not enough → refusal with
  "need / free".
- Confirmation (`confirm: true`) → a job: one `.pmtiles` per region, cut by `versatiles`
  in its own process group.
- **Progress:** the job publishes events (`rustmad/maps/events/progress`): region, regions
  done/total, bytes done/total, percent, ETA. The page shows a progress bar over SSE
  (`/c/maps/events`); `GET /api/state` returns the same numbers.
- Restart during a job → state `interrupted`; "Resume" cuts only unfinished regions; the temp
  file of the interrupted region is removed.
- A new selection or a new download during a job → 409. A deselected region's file is
  removed only after the job succeeds.

### 7.4 Maps tab

- MapLibre map: zoom, pan, layer toggles, attribution "© OpenStreetMap contributors, VersaTiles".
- Tiles: `/c/maps/public/tiles/{z}/{x}/{y}` from the first region file that has the tile
  (all files are cuts of one planet, so border tiles are the same). Missing tile → 204;
  broken file → logged and skipped, never 500.
- Style follows the rustmad theme (dark style for the terminal theme).
- Place search and routing come in later parts.

### 7.5 MCP tools (1a)

- Read: `maps_regions` (catalog and selection with state), `maps_job` (progress).
- Write (pending action, human confirms): `maps_select` (regions, zoom), `maps_download`.

### 7.6 Data

- `<maps.dir>`: `catalog.json`, `selection.json`, `state.json`, `tiles/<region>.pmtiles`,
  `assets/` (style, fonts, sprites, MapLibre).
- Docker and local: `<install dir>/data/maps` (Docker: a bind mount, not a named volume —
  maps grow to tens of GB and must not fill the Docker Desktop VM disk; **Claude's call**);
  FreeBSD: `/var/db/rustmad-maps` (or the storage section `<storage>/maps/`).

### 7.7 Install in every mode

`rustmad-install` (Docker, local) gains:
- questions and flags: `--mqtt-host`, `--mqtt-port`, `--mqtt-user`, password from a dialog or
  the environment (`MQTT_PASSWORD`), never as a flag; `--components=maps`;
- writes `[mqtt]` into `rustmad.toml`, the registry entry in `components.toml`, and
  `maps.toml` with a fresh token (mode 600);
- Docker: service `maps` built from `deploy/docker/maps.Dockerfile` (with the `versatiles`
  CLI); local: `cargo build -p rustmad-maps`, `cargo install versatiles`, a service unit
  (systemd/launchd) or a line in the Windows start script;
- prints the read tools to add to ZeroClaw `auto_approve`.

FreeBSD installer: service `maps` (template `deploy/rustmad-maps/freebsd/provision.sh`);
it already has the MQTT options. The nginx limit for `/c/` (`burst=60`) is raised for tiles.

### 7.8 Spike first

Before code: build `versatiles` on FreeBSD and in the Docker image; probe the planet
(tile schema, compression, zoom range); cut a small region (for example Liechtenstein) at
zoom 10, 12, 14 → size ratio table; find style, fonts and sprites with licences; check that
the style works offline in MapLibre; check what an interrupted cut leaves on disk.
Result: `docs/maps-spike-versatiles.md`.

## 8. Later parts (each with its own plan)

1b. Raster layers: relief (Copernicus DEM → hillshade and contours with GDAL), population
    (GHSL), imagery (Sentinel-2 cloudless).
2.  Routing "away from people": graph + CCH, settings as three levels (a little / strongly /
    forbidden — **Claude's call**), blockages, chokepoint report with fallback crossings,
    print (browser print CSS, map pages with a UTM/MGRS grid).
3.  Wikipedia link and assistant: article coordinates (`geo` microformat) and infobox
    population from ZIM into an R-tree; "articles within N km of the route"; a ZeroClaw
    skill for navigation with short tool answers (7–8B models on CPU).
4.  Portable copy on a laptop (ready files from the server).
5.  Sea: area tree (IHO sea areas), GEBCO depths, OpenSeaMap objects, climatology (NGA pilot
    charts, IBTrACS storms), user-drawn hazard zones with a required source, sea routing,
    celestial navigation (offline ephemerides, line of position).
6.  Dead reckoning: device sends JSON lines over USB serial (odometer, heading, time);
    map matching on land; manual fixes; error circle.

## 9. Left to the builder

- Tile schema and style details after the spike.
- Exact estimate ratios and penalties (from measurements).
- File formats for places, routes and blockages (FlatGeobuf or own JSON).
- Names and texts in the locale catalogs (en, ru first).

## 10. Part 2a — first route (approved 2026-11-30)

Split of part 2 (user): **2a** first route; **2b** blockages and re-routing, chokepoint
report with fallback crossings, "avoid people", print. Spike: `docs/maps-spike-cch.md`
(crate `cch`, chain compression required).

- **Layer "Routing"** in the selection (`routing: true`): for every selected region the
  job also downloads the Geofabrik PBF (resume with HTTP Range, `.md5` check) into
  `<dir>/pbf/`, then builds one graph from all PBFs (border nodes match by OSM id).
- **Graph build** (background, with progress): car profile (**Claude's call**; walking and
  cycling later): `highway` motorway … residential, living_street, service, track, *_link,
  `route=ferry`; drops `access`/`motor_vehicle` = no/private; `oneway` (yes/1/-1,
  roundabouts). Chains are compressed: graph nodes are way ends and junctions; an arc keeps
  its geometry, length, class, flags (bridge, tunnel, ferry, track) and a default speed by
  class. Files in `<dir>/graph/`; the contraction order is stored, the CCH is rebuilt on
  load (about a second).
- **Route:** points (start, via, finish) snap to the nearest road vertex (R-tree `rstar`).
  Settings per request, each `allow | little | strong | forbid` (×1, ×2, ×5, ∞):
  motorway, trunk, primary, ferry, tunnel, bridge, track. Weight = travel time × factors;
  a metric per settings set is cached (customization ≈ 0.1 s). Answer: GeoJSON line,
  length, time, counts of bridges / tunnels / ferries on the route.
- **UI:** "Routing" check box next to the zoom; on the map a click adds a point, "Clear"
  removes them, settings in a panel; the route is drawn with its length and time.
- **MCP:** `maps_route` (read): points as `[lon, lat]`, settings; short text answer.

## 11. Part 2b — blockages, chokepoints, avoid people, print (approved 2026-12-01)

Three steps, each with its own plan: (1) graph v2, blockages, chokepoint report with
fallback crossings; (2) avoid people; (3) print.

- **Graph v2:** arcs keep road names (`name`, else `ref`); node tags give arc flags
  `border` (`barrier=border_control`) and `toll` (`barrier=toll_booth`); places with
  `place` + `population` + `name` are stored. An older graph is "not ready, rebuild".
- **Blockages:** a point with a radius (100 m … 5 km) and a label, in
  `<dir>/blockages.json`. Arcs with any geometry point inside a blockage are forbidden.
  Added by a right click on the map, listed and removable; the agent proposes
  (`maps_block_add`, `maps_block_remove` — human confirms); `maps_blockages` reads.
- **Chokepoint report** (on request, not on every route): along the route, in order —
  bridges with a run ≥ 150 m (**Claude's call**), tunnels, ferries, border points, toll
  points; road name, position. For up to 10 biggest ones a fallback: the route with that
  chokepoint forbidden, extra length and time (none → "no way around").
- **Avoid people:** zone radius grows with population (≈ 1 km at 1 000, 10–15 km at
  1 000 000 — **Claude's call**); setting "people" with the four levels.
- **Print:** route sheet (legs by road changes: road, distance, total, bearing; places
  on the way; chokepoints and fallbacks) and map pages along the route at one scale with a
  UTM/MGRS grid; browser print CSS.

## 12. Part 2c — route panel and the "people" layer (approved 2026-12-02)

**Why.** A live try (Kraków → Dubrovnik on a Croatia-only install) showed: no visible
"build" step, no way to remove one point, and a raw English error for a point outside the
downloaded regions. The download controls crowd the route controls.

**Deferred (user, 2026-12-02):** relief and satellite layers of part 1b — too heavy
(elevation 331 GB, imagery 1.56 TB for the planet); a lighter source is needed first.

**Approaches.** (a) Keep one side panel, add buttons — the crowding stays. (b) **Downloads
in a modal dialog, the route in the main window** — chosen (user). (c) Separate pages for
downloads and route — more clicks, the map is lost between them.

**Design:**
- Main window: map plus the route panel. A "Regions" button opens a modal dialog with the
  region tree, zoom, routing layer, estimate, download, resume and progress (unchanged
  behaviour, moved). The dialog closes with Esc.
- Route panel: place search; the list of points (name from the search, else coordinates)
  with ✕ (remove), ↑ ↓ (order); markers can be dragged; "Build" and "Clear" buttons; the
  result line. Report, articles, print and blockages are folded sections (`<details>`).
- A click on the map adds a point. The route is built only by "Build". After any change
  (point, order, setting, blockage) a built route is marked out of date (**Claude's call**:
  the line is drawn faded and the result line says "out of date").
- A point with no road near it: the error JSON gets `point` (index); the UI says "Point N
  is outside the downloaded regions (no road within 5 km)" from the locale catalog.
- Layers section: check box "People" — zones around populated places, the same circles as
  the "avoid people" setting. API `GET /api/people?bbox=w,s,e,n` → `[{lon, lat, radius_m,
  name, population}]`, largest first, at most 5000 (**Claude's call**). Fill opacity grows
  with population (**Claude's call**).

**Left to the builder:** names in the locale catalogs; dialog markup and style in the
existing theme; how the dragged marker updates its list row.
