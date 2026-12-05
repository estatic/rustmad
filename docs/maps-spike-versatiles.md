# Spike: VersaTiles for map extracts (2026-11-30)

Result of Task 1 of `docs/superpowers/plans/2026-11-30-maps-1a-base-map.md`. Values here are
pinned in `rustmad-maps` (config defaults and `src/assets.rs`).

## CLI

- Crate `versatiles` 5.16.0 (crates.io, ~91k downloads, updated 2026-11-25).
- Install: `cargo install --locked versatiles`. Linux x86_64: 3 min 50 s (4 cores).
  FreeBSD 15: 22 min (see "FreeBSD build").
- Cut command:
  ```sh
  versatiles convert -c gzip --bbox <w,s,e,n> --max-zoom <z> <planet_url> <out>.pmtiles
  ```
  Flags: `-b/--bbox lon_min,lat_min,lon_max,lat_max`, `--bbox-border <int>`, `--min-zoom`,
  `--max-zoom`, `-c/--compress uncompressed|gzip|brotli|zstd`, `--dry-run`.

## Planet

- `https://download.versatiles.org/osm-vector/osm-vector.20261027.versatiles`
  (66,636,533,284 bytes, `Accept-Ranges: bytes`). Undated alias:
  `…/osm-vector/osm-vector.versatiles`.
- **Pin the dated URL**: all regions must be cut from the same planet, or border tiles differ.
- Meta: schema `shortbread@1.1`, MVT, zoom 0–14, OSM data of 2026-10-19, built by Planetiler.
  Attribution: "© OpenStreetMap contributors".
- The CLI reads the remote planet by HTTP ranges: the tile index (70,307 blocks, ~1 s), then
  only tiles inside the bbox. The download is about the size of the output file. The 66 GB
  planet is never downloaded.

## Sizes and time (gzip tiles unless noted)

| Region (Geofabrik id) | bbox (w,s,e,n) | bbox km² | z10 | z12 | z14 |
|---|---|---|---|---|---|
| `liechtenstein` | 9.4711,47.0477,9.6362,47.2713 | ~311 | 0.88 MB, 6 s | 1.61 MB, 6 s | 5.57 MB (brotli) / 5.94 MB (gzip), 8–9 s |
| `monaco` | 7.4086,43.4838,7.5957,43.7529 | ~451 (mostly sea) | 0.60 MB, 4 s | 0.71 MB, 6 s | 1.17 MB, 8 s |

Estimate model (conservative, land-dense area): `bytes = 600 KB + bbox_km2 × ratio[z]`,
`ratio` in bytes/km²: z10 900, z11 1 600, z12 3 300, z13 8 000, z14 19 000.
Sea and sparse land make the real size smaller; the estimate is an upper bound for the
disk check. Refine with a larger region in the Task 11 end-to-end check.

## Tile compression

- The planet tiles are **brotli** (PMTiles header `tile_compression = 3`). Browsers send
  `Accept-Encoding: br` only over HTTPS; Docker and local modes run on `http://localhost`.
- **Decision:** cut with `-c gzip` (header `tile_compression = 2`, +7 % size) and serve tiles
  with `Content-Encoding: gzip`.

## Interruption

- The CLI writes to `.<out>.tmp` in the output folder (for example `.monaco.pmtiles.tmp`) and
  renames it to `<out>` at the end.
- SIGTERM: exit code 143; the CLI removes the temp file itself. After a hard kill
  (SIGKILL, power loss) the temp file can stay: on start, `rustmad-maps` deletes
  `tiles/.*.pmtiles.tmp`.
- **Progress:** the temp file grows during the cut, so `bytes_done` = its size, polled every
  2 s. The CLI also draws a progress bar on stderr (ANSI, for a terminal); not used.

## Style, fonts, sprites, client

| Asset | URL | sha256 | Size | Licence |
|---|---|---|---|---|
| Styles | `https://github.com/versatiles-org/versatiles-style/releases/download/v9.1.3/styles.tar.gz` | `c294d0a6e9150cc908bf4a9152f71206b95453ba0d9aaa924f098ea5a7bd9e67` | 1,164,407 | MIT (versatiles-style) |
| Sprites | `https://github.com/versatiles-org/versatiles-style/releases/download/v9.1.3/sprites.tar.gz` | `f5c7514afe3c64ff9902c358a4b167cb63d3df56d7fecdf1ebc6afe182358c58` | 855,493 | MIT / CC0 icons (check per sprite set) |
| Fonts (Noto Sans) | `https://github.com/versatiles-org/versatiles-fonts/releases/download/v3.0.1/noto_sans.tar.gz` | `f58be6be2eb3d127b6ff1c90d828b69ff4807d1d88cd13a43930943fda0e334e` | 31,304,823 | SIL OFL 1.1 |
| MapLibre GL JS | `https://registry.npmjs.org/maplibre-gl/-/maplibre-gl-6.20.0.tgz` (`package/dist/maplibre-gl.js`, `.css`) | `6e38bea528895e64b5c9fd14971233bb863566a627b97073c0e18c567c277451` | 6,560,075 | BSD-3-Clause |

- Styles: `colorful` (light) and `colorful-dark` (dark, for the terminal theme); files
  `<style>/en.json`. Fonts used: `noto_sans_regular`, `noto_sans_bold` (glyph PBFs).
  Sprite set: `base`.
- Style URLs to rewrite to local paths under `/c/maps/public/assets/`:
  `glyphs` (`https://tiles.versatiles.org/assets/glyphs/{fontstack}/{range}.pbf`),
  `sprite[].url` (`https://tiles.versatiles.org/assets/sprites/base`),
  `sources.*.tiles` (→ `/c/maps/public/tiles/{z}/{x}/{y}`).
- Labels: the style uses `["coalesce", ["get","name_en"], ["get","name"]]`; the tiles carry
  `name_<lang>` for many languages (including `name_ru`, `name_pl`, `name_de`). Rewrite
  `name_en` to `name_<app language>`.

## FreeBSD build

- FreeBSD 15.1, rustc 1.98.1: `cargo install --locked -j 2 versatiles` builds without patches
  (21 min 54 s with `-j 2` and `nice`, next to a running index migration).
- The same Liechtenstein z14 cut on FreeBSD: 8.8 s, 5,938,723 bytes — identical to Linux.
- No FreeBSD package; the jail template builds the CLI with cargo.
