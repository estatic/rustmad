# Maps 2b step 2 — avoid people — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans.

**Goal:** A route setting "people" (allow / little / strong / forbid) penalizes roads inside zones around populated places.
**Spec:** `docs/superpowers/specs/2026-11-30-maps-design.md` §11.

Rulings (Claude's call): zone radius `clamp((population / 1000)^0.4 km, 0.5, 15)`; an arc is in a zone when its first, middle or last geometry point is; factors ×2 / ×5 / ×20 — "forbid" is ×20, not a ban, because start and finish usually lie in towns.

### Task 1: zones and the setting
`route::zone_radius_m(pop) -> f64`; `Router` precomputes `arc_people: Vec<bool>` from `graph.places`; `Settings.people: Level`; weight factor.
Tests: `zone_radius_grows_with_population`, `strong_people_takes_the_loop_around_town`, `little_people_keeps_the_short_way`, `forbid_people_still_reaches_a_town`.

### Task 2: UI, MCP text, docs
Select "people" in the settings; MCP description; README/ROADMAP; Croatia check (Zagreb–Split with people strong).
