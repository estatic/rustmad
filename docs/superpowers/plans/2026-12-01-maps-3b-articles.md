# Maps 3b — Wikipedia articles on the map — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans.

**Goal:** The core knows coordinates of library articles (from ZIM HTML) and answers "articles near a point / along a line"; the maps page and print sheet show them; the assistant asks `library_near`.
**Spec:** maps design §8 part 3 (approved split 3a/3b/3c, 2026-12-01).

Rulings (Claude's call): coordinates from the `geo` microformat (`<span class="geo">lat; lon</span>`) or a geohack link (`params=…`); infobox population is NOT extracted in this step (language-specific; OSM population serves routing) — deferred; the geo index is a separate light pass over ZIM HTML (no embeddings), a background job `geo` (POST /ops/geo/index, CLI `geo-index`) with progress; files `<index dir>/geo/<book>.jsonl`; reads are public like `/library` (`GET /geo/near`, `POST /geo/along` like `/chat`: Origin + Host checks).

### Task 1: coordinates from article HTML
`zim_reader::ZimReader::article_html(id) -> (title, url, html)`; `geoindex::coords(html) -> Option<(f64, f64)>`.
Tests: geo span decimal; geohack DMS and decimal params; S/W signs; out of range → None; no coordinates → None.

### Task 2: geo index files and queries
`geoindex::build_book(zim, out, progress) -> usize`; `GeoIndex::load(dir)`; `near(lat, lon, radius_m, limit)`; `along(line, radius_m, limit)` with `at_km`.
Tests: synthetic files; nearest first; along in route order; fixture ZIM builds without error.

### Task 3: job, CLI, API, MCP
`POST /ops/geo/index` (job `geo`, progress), CLI `rustmad-core geo-index <config>`, `GET /geo/near`, `POST /geo/along`, MCP `library_near` (read, in `/mcp`).
Tests: access rules, answers, MCP listing.

### Task 4: maps UI and print
"Articles along the route" toggle: markers + list with reader links; print sheet section "Articles on the way".

### Task 5: docs and a real ZIM check.
