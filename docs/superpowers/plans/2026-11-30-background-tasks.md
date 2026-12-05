# Background tasks on the Status page — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** One list of background tasks (core jobs, component jobs, index migration) with progress and ETA on the Status page and for the assistant.

**Architecture:** `crate::tasks` builds `Vec<Task>` from three sources: `IngestService` jobs, the last component events kept by the MQTT bus, and `<index dir>/migrate.progress.json` written by `migrate-index`. Served at `GET /ops/jobs`, shown by `ops.js` in the Status section, exposed as MCP `ops_jobs`.

**Tech Stack:** Rust (axum, serde), vanilla JS in `static/ops.js`.

**Spec:** `docs/superpowers/specs/2026-11-30-background-tasks-design.md`

## Global Constraints

- `/ops/jobs` needs operations access, like `/ops/jobs/{id}`.
- Task JSON: `{"id","kind","title","state","done","total","percent","eta_secs","updated"}`; `kind` ∈ `index|reindex|curate|translate|component|migrate`; `state` ∈ `running|done|failed|stalled`.
- Finished tasks older than 24 h are not listed.
- UI texts in `locales/*.toml`; English code comments.
- After every task: fmt, clippy `-D warnings`, `cargo test --workspace`.

## Review Focus

1. Broken or half-written `migrate.progress.json` → migration entry missing, never a 500.
2. A component event with a malformed `data` → ignored, list still served.
3. `total = 0` → percent 0, no ETA, no division by zero.

---

### Task 1: `crate::tasks` model and core jobs

**Files:** Create `crates/rustmad-core/src/tasks.rs`; modify `src/lib.rs`, `src/jobs.rs` (`IngestService::list() -> Vec<JobStatus>` with live elapsed/ETA, `finished_at` kept). Test `crates/rustmad-core/tests/tasks.rs`.

**Interfaces — Produces:** `pub struct Task { id, kind, title, state, done: u64, total: u64, percent: f32, eta_secs: Option<u64>, updated: u64 /* unix s */ }`; `pub fn from_job(j: &JobStatus, now: u64) -> Task`; `pub fn percent(done, total) -> f32`.

- [ ] Tests: `percent_zero_total`, `job_maps_articles`, `reindex_uses_files`, `finished_older_than_day_dropped` (via `tasks::collect`).
- [ ] FAIL → implement → PASS → commit `feat(core): background task model from ingest jobs`.

### Task 2: component tasks from bus events

**Files:** Modify `src/components/bus.rs` (keep `last_task: Mutex<HashMap<String, (String /*event*/, Value, u64)>>` on `progress|done|failed`); `src/tasks.rs` (`from_component`).

- [ ] Tests: `component_progress_becomes_task` (maps payload with `regions_done/total`, `percent`, `eta_secs`, `region`), `done_event_ends_task`, `bad_event_ignored`.
- [ ] FAIL → implement → PASS → commit `feat(core): component jobs in the task list`.

### Task 3: migration progress file and log lines

**Files:** Modify `src/index/migrate.rs` (State gains `moved: u64` with serde default; after each batch write `migrate.progress.json` atomically; log a line when the whole percent grows by ≥ 1); `src/tasks.rs` (`from_migration(dir, now)`; stale > 600 s and not done → `stalled`).

- [ ] Tests: `migrate_writes_progress_file` (existing migrate test harness, file has done = total at the end), `progress_lines_every_percent`, `broken_progress_file_ignored`, `stale_migration_is_stalled`.
- [ ] FAIL → implement → PASS → commit `feat(index): migrate-index progress file and per-percent log lines`.

### Task 4: `GET /ops/jobs` and MCP `ops_jobs`

**Files:** Modify `src/http.rs` (route), `src/mcp.rs` (tool `ops_jobs`, read only, in `/mcp/ops`), `agent/zeroclaw.toml` (operator lists), `agent/skills/ops.md` (+ `docs/ru/agent/skills/ops.md`).

- [ ] Tests: `ops_jobs_needs_ops_access`, `ops_jobs_lists_running_first`, `mcp_ops_jobs_listed`.
- [ ] FAIL → implement → PASS → commit `feat(core): GET /ops/jobs and MCP ops_jobs`.

### Task 5: Status page section

**Files:** Modify `src/ui.rs` (section markup in the Status shell), `static/ops.js` (poll `/ops/jobs` every 5 s; a row with a `<progress>`, percent, ETA as "2 h 5 min left"), locales.

- [ ] Tests: `status_page_has_tasks_section` (ui test), JS test if Node is present (`format_eta`).
- [ ] FAIL → implement → PASS → commit `feat(ui): background tasks on the Status page`.

### Task 6: docs

- [ ] README example prompt `What is running in the background?`; ROADMAP line; `docs/disk-index.md` (+ru) progress file. Commit `docs: background tasks`.
