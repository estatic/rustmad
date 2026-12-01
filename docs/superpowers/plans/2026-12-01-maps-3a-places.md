# Maps 3a — place search — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans.

**Goal:** Find places by name (any script, no diacritics needed) and route between place names.
**Spec:** `docs/superpowers/specs/2026-11-30-maps-design.md` §8 (part 3), approved split 3a/3b/3c (2026-12-01).

Rulings (Claude's call): places = `place` ∈ city, town, village, hamlet, suburb with a `name`; population optional (zones only with population); other names from `name:ru|en|pl|de`, `int_name`; folding = NFD without marks, lower case, đ→d, ł→l, ø→o, ß→ss; ranking exact > prefix > contains, then population.

### Task 1: graph places v3 + search
`Place.names: Vec<String>`; places without population kept (population 0); people zones skip 0; `Router::find_place(q, limit) -> Vec<PlaceHit>`; `geo::fold(s)`.
Tests: `places_without_population_kept`, `fold_removes_marks`, `find_by_russian_name`, `ranking_exact_prefix_contains_population`.

### Task 2: names in route requests, API, MCP, UI
`PointArg` (coordinates or a name) in route/report/sheet; `RouteError::UnknownPlace`; `GET /api/places?q=&limit=`; MCP `find_place` (read); `maps_route` points accept names; search box on the Maps page (click adds a point).
Tests: API/MCP/UI.
