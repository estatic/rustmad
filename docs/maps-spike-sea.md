# Maps 5a spike: sea data and tags (2026-12-05)

Findings for plan 5a-1 (sea objects) and plan 5a-2 (depth download and render).

## 1. Seamark tags in the Croatia PBF

`cargo run --release -p rustmad-maps --example seamark_survey -- croatia.osm.pbf`
(Geofabrik, 2026-12-02, 194 MB).

Most common `seamark:type` values (element, count):

| type | node | way | relation |
|---|---|---|---|
| rock | 1193 | 10 | 2 |
| light_minor | 647 | 2 | |
| mooring | 410 | 2 | |
| small_craft_facility | 198 | 46 | |
| notice | 162 | | |
| harbour | 140 | 144 | 11 |
| buoy_lateral | 143 | | |
| beacon_lateral | 127 | | |
| anchorage | 120 | 3 | 1 |
| obstruction | 2 | 93 | |
| buoy_special_purpose | 74 | | |
| marine_farm | 2 | 55 | 2 |
| beacon_cardinal | 44 | | |
| wreck | 43 | 6 | |
| beacon_isolated_danger | 43 | 1 | |
| light_major | 21 | 1 | |
| buoy_cardinal | 20 | | |
| buoy_isolated_danger | 11 | | |
| others (seabed_area, cable_submarine, sea_area, seagrass, landmark, gate, restricted_area, …) | < 45 each | | |

Other tags: `natural=coastline` ways 3010; `leisure=marina` 236 nodes + 170 ways;
`natural=reef|shoal` 196.

Light tags (`seamark:light:*` key sets, top):

- 300 — `character,colour,height,period,range,reference,sequence`
- 99 — the same + `group`
- 93 — `character,colour`; 40 — `colour` only
- **~190 sector lights** use numbered keys: `seamark:light:1:character`, `1:colour`,
  `1:sector_start`, `1:sector_end`, … up to `4:`.

Consequences for Task 2:
- Hazards: `rock` (1205) is the main one; `obstruction` is mostly ways (93) — hazard ways
  must keep every node. `wreck` 49.
- `light_text` must read the numbered sector keys when the plain keys are missing
  (use sector 1 for the text; mark it "sectored" later in 5a-2).
- `harbour` ways (144) and relations (11): ways → first node; relations are skipped in
  5a-1 (11 objects).
- `mooring`, `small_craft_facility`, `marine_farm` → `Other` (shown, not hazards).
  `marine_farm` may become a hazard later (fish farms are a real obstacle).

## 2. Depth: EMODnet DTM 2024

- **Scriptable source:** EMODnet ERDDAP, dataset `bathymetry_dtm_2024`
  (`https://erddap.emodnet.eu/erddap/griddap/bathymetry_dtm_2024`). Subset by bbox in
  the URL, no tiles needed:
  `…/bathymetry_dtm_2024.nc?elevation_max[(lat0):1:(lat1)][(lon0):1:(lon1)]`
- Grid: 1/16′ = 0.0010417° (≈ 115 m N–S, ≈ 85 m E–W at 43°N); covers 15–90°N, 36°W–43°E;
  72000 × 75840 cells.
- Variables: `elevation` (mean), `elevation_max` (shallowest sounding in the cell),
  `elevation_min`, `interpolation_flag` (1 = extrapolated, no real soundings),
  `value_count`, `stdev`. Values: metres, **negative = below LAT** (Lowest Astronomical
  Tide, the chart datum), NaN on land.
- **Use `elevation_max` for leg checks** (the shallowest value: a safe side), and flag
  cells with `interpolation_flag = 1` as lower accuracy.
- Check point 43.5° N, 16.4° E: `elevation` −42.7 m, `elevation_max` −39.4 m,
  `elevation_min` −44.4 m, 441 soundings, flag 0.
- `.geotif` output of ERDDAP is 8-bit (scaled) — **not usable**. Use `.nc` (NetCDF 3,
  uncompressed): 193 × 193 cells of f32 + i8 = 195 KB, answer in < 1 s.
- Size estimate: Croatian sea bbox (42.3–45.6° N, 13.2–19.5° E) ≈ 3200 × 6050 cells ≈ 77 MB
  per f32 variable. Download in 1° × 1° pieces (960 × 960 cells, ≈ 3.7 MB) through the
  download queue; convert to our own grid file.
- Licence (dataset `license` attribute): "The data may be used and redistributed for free
  but is not intended for legal use, since it may contain inaccuracies. … makes any
  warranty …". Summary: "The data in the EMODnet Grid should not be used for navigation
  or any purpose relating to safety at sea." → The UI and print show this line next to
  the attribution; the leg check stays an aid, never "safe to navigate".

## 3. Depth: GEBCO

- GEBCO 2025 (15″ ≈ 450 m): download app with a bbox (manual) or OPeNDAP at CEDA.
  No ready script endpoint found.
- **GEBCO 2020** is on NOAA ERDDAP (`coastwatch.pfeg.noaa.gov/erddap/griddap/GEBCO_2020`)
  with the same subset URL form; check point 43.5, 16.4 → −29 m (MSL datum, coarse).
- Decision: **EMODnet only first** (it covers all of Europe and the Mediterranean).
  GEBCO comes later for areas outside EMODnet: GEBCO 2025 via CEDA OPeNDAP if it works
  from a script, else GEBCO 2020 via ERDDAP. Datum differs (MSL vs LAT): say so in the
  accuracy text.

## 4. Reading the grid in Rust

- Crate `netcdf3` 0.5 (pure Rust, no C library) reads the ERDDAP `.nc`:
  `FileReader::open`, `read_var("elevation_max")` → `DataVector::F32`, row-major
  `[lat][lon]`, latitude ascending. Value at 43.5, 16.4 read as −39.445 (matches the
  server).
- Plan for 5a-2: the download phase converts each `.nc` piece into our own grid file
  (header: bbox, step, source; body: f32 depth positive down, plus a flag byte), so
  `DepthGrid` reads it with a plain memory map; `netcdf3` stays only in the converter.
  No GeoTIFF crate needed.

## Sources

- EMODnet ERDDAP search and dataset info:
  https://erddap.emodnet.eu/erddap/info/bathymetry_dtm_2024/index.html
- EMODnet DTM 2024 release: https://emodnet.ec.europa.eu/en/emodnet-bathymetry-dtm-2024-release
- EMODnet product catalogue (tiles, formats):
  https://emodnet.ec.europa.eu/geonetwork/srv/api/records/cf51df64-56f9-4a99-b1aa-36b8d7b743a1
- GEBCO 2025 grid: https://www.gebco.net/data-products-gridded-bathymetry-data/gebco2025-grid
- GEBCO 2020 on NOAA ERDDAP: https://coastwatch.pfeg.noaa.gov/erddap/griddap/GEBCO_2020
