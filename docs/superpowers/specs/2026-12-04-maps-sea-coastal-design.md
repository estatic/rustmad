# Maps, part 5a: sea charts for coastal sailing — design

Parent design: `2026-11-30-maps-design.md` (part 5). This document covers the first sea step:
coastal sailing. Open-sea passages, sea routing, climatology and celestial navigation come
later, each with its own design.

## 1. Intent and why

The user sails along coasts (first case: the Adriatic: islands, marinas, anchorages). The
charts matter **underway** (offline, on board) and **for preparation ashore**. Users can be
experienced or not: the program must protect a beginner without getting in an expert's way.

A route is set by hand, point by point, the way coastal sailors work. The program does not
decide the way; it **checks** each leg and shows every danger it knows, with its source and
accuracy. The human decides.

## 2. Goals

1. A **Sea** mode of the Maps page: depth layer (shading by depth bands + contour lines),
   sea marks and lights, harbours, marinas, anchorages, rocks, wrecks, obstructions.
2. **Downloads** per region, like routing: a "Sea" check box in the Regions dialog takes the
   depth grid for the region's sea area and extracts sea objects from the region's PBF (the
   PBF download is shared with routing).
3. **Manual sea route**: points by click or by name (marina, anchorage, port, light); legs
   with course (true and magnetic), distance (nautical miles), time at the user's speed;
   totals; editable like the land route panel.
4. **Leg check** for every leg, by the boat settings:
   - least depth along the leg against draft + under-keel margin;
   - land: the leg crosses the coastline;
   - hazards (rock, wreck, obstruction, reef/shoal marks) closer than the hazard distance;
   - no data: parts of the leg with no depth data are a warning, never "safe".
   Each warning names the place on the leg, the source (EMODnet / GEBCO / OSM) and its
   accuracy ("depth grid ≈ 115 m — rocks smaller than a cell are not in it").
5. **Boat and experience settings**: draft, speed (kn), under-keel margin, hazard distance;
   a profile picks the defaults — **Beginner** (margin 1.0 m, hazards 200 m, warnings must be
   acknowledged before printing), **Experienced** (0.5 m, 50 m, no acknowledgement),
   **Custom**. Default speed 5 kn. Stored per user like the land route settings.
6. **Print**: a passage sheet (legs: from–to, course °T/°M, distance, time, least depth,
   hazards near the leg, lights seen on the way with their character, harbours on the way)
   and chart pages along the route — the land print module with a sea grid (lat/lon in
   degrees and minutes).
7. **Assistant**: MCP tools `sea_check` (check a list of points with the boat settings),
   `sea_places` (marinas, anchorages, ports near a point or by name); the navigator skill
   learns sea words. Answers name sources and accuracy.

## 3. Non-goals

- Automatic sea routing (next sea step, as a hint on top of this).
- Tides and currents, weather, climatology, AIS, celestial navigation.
- Live position (GPS, dead reckoning) — part 6.
- Certified navigation (ECDIS, official S-57 / S-101 charts).

## 4. Anti-goals (a failure even if it "works")

- A leg with missing data, or depth from a coarse grid, is shown as "safe".
- A leg over land, or past a known rock within the hazard distance, gets no warning.
- Depth, a mark position or a light character is shown without its source.
- Anything needs the internet underway.
- A beginner can print a passage sheet without seeing its warnings.

## 5. Data

| What | Source | Licence | Notes |
|---|---|---|---|
| Depth, Europe | EMODnet Bathymetry DTM 2024, GeoTIFF float32 tiles (59 tiles, 1/16′ ≈ 115 m) | check the tile metadata before redistribution; attribution in the UI | download per tile intersecting the region's bbox |
| Depth, elsewhere | GEBCO 2025 grid (15″ ≈ 450 m), sub-grid by bbox | public domain-like, attribution | fallback where EMODnet has no data |
| Sea objects | OSM `seamark:*` tags (the OpenSeaMap data) + `natural=coastline`, `leisure=marina`, `natural=reef/shoal` | ODbL, attribution | from the same Geofabrik PBF as roads |
| Magnetic variation | WMM2025 coefficients (small file, public domain) | public domain | shipped with the binary |

**Claude's call:** both grids are stored as they come (GeoTIFF float32) and sampled directly
for leg checks; the depth layer for the map is rendered from them into raster tiles (depth
bands + contours drawn in) in one PMTiles file per region. Seamarks are stored as one JSON
(or FlatGeobuf) file per region with their tags, shown by MapLibre as symbols.

## 6. Design

### 6.1 Selection and downloads

- `Selection` gets `sea: bool` (like `routing`). Sea on → PBF needed (shared with routing).
- New job phases after tiles and PBF: `depth` (depth tiles via the download queue, like PBF)
  and `sea` (extract seamarks and coastline from the PBF; render depth tiles). Progress for
  each, as for every long task.
- The size estimate adds the depth tiles (EMODnet tile sizes are known per tile id; GEBCO
  sub-grid by bbox area) and a rough seamark size.

### 6.2 Storage (`<maps dir>/sea/`)

- `depth/<tile>.tif` — raw grids; `depth/index.json` — tile ids, bboxes, source, resolution.
  In code depth is positive down (metres); the sources' sign is converted at reading.
- `<region>.seamarks.json` — objects: kind, position (point or line), name, light character
  (`seamark:light:*` → "Fl(2)10s 15m 8M" text), source id (OSM node/way).
- `<region>.coast.bin` — coastline segments (for the land check; R-tree at load).
- `<region>.depth.pmtiles` — rendered depth layer.

### 6.3 Leg check (`sea::check`)

Input: points, boat settings. For each leg, sample the great-circle line every
≤ ½ grid cell of the best source covering the point:
- depth = the grid value at the sample (no interpolation that could hide a shoal: take the
  minimum of the cell and its neighbours along the line); least depth and its position;
- source of each sample (EMODnet / GEBCO / none);
- land: leg segment intersects a coastline segment (R-tree), or a sample on a land cell;
- hazards: seamarks of hazard kinds within the hazard distance of the leg (R-tree by bbox,
  exact distance to the segment).

Output per leg: course °T, °M (WMM at the leg start), distance NM, time, least depth +
position + source, list of warnings (kind, position, distance from the leg, source,
accuracy text), status: `ok` / `warn` / `danger` (land, depth < draft + margin, hazard
inside half the hazard distance).

### 6.4 UI

- Maps page mode switch **Land / Sea** (key `s` in the map); Sea mode: depth + seamark
  layers on, units NM/kn, the route panel becomes the sea route panel (points, legs table,
  boat settings, profile, warnings list; click a warning → map goes there).
- Attribution line names EMODnet / GEBCO / OpenSeaMap-OSM; the depth legend states the grid
  resolution in view ("depth grid ≈ 115 m here").
- Beginner profile: "Print" asks to tick "I have read the warnings" when there are any.

### 6.5 Print

Reuse the land print module: sheet layout with sea columns, chart pages with the depth and
seamark layers, lat/lon grid in degrees and minutes, scale bar in NM.

### 6.6 Assistant

- `sea_check {points, boat?}` → legs with status and warnings (short text for 7–8B models).
- `sea_places {near | name, kind?}` → marinas, anchorages, ports, lights.
- The navigator skill: when the user asks for a sea passage, set points, call `sea_check`,
  read the warnings first, never call a leg safe when the tool says `warn`/`danger`.

## 7. Approaches considered

- **A — chart + manual route with leg checks (chosen by the user).** Matches how coastal
  sailors plan; the data's limits are shown, not hidden.
- B — automatic sea routing first: more work; near the coast a 115–450 m grid can lead a
  boat over a shoal or rocks missing from the data — more dangerous for a beginner than no
  route. Comes later as a hint.
- C — ready OpenSeaMap raster tiles offline: quick, but a picture: no leg checks, no search,
  no print data.

## 8. Order of work (Claude's call)

1. Spike: EMODnet tile download and licence; how to get a GEBCO sub-grid by bbox (or ship
   only EMODnet first if there is no offline-friendly way); read GeoTIFF float32 in Rust
   (crate choice); render one depth tile; seamark tag survey on the Croatia PBF (kinds and
   counts).
2. Seamarks + coastline extraction; Sea layers on the map; sea places search.
3. Depth download + storage + depth layer.
4. Leg check (`sea::check`), boat settings and profiles, sea route panel.
5. Print; MCP tools and the navigator skill.
6. Live check on the Adriatic (jail install).

## 9. Left to the builder

- GeoTIFF crate, PMTiles writing (or another raster tile container MapLibre reads offline).
- Seamark icon set (own simple SVGs or a licence-compatible set; INT-1-like shapes).
- Exact sampling step and hazard kinds list after the tag survey.
- Text of warnings in the locale catalogs (en, ru first).
