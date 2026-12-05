# Background tasks on the Status page (design)

Date: 2026-11-30. Status: approved by the user 2026-11-30 (short design).

## Intent

The user must see, without guessing, which long tasks run in the background, how far they
are and when they end (the live index migration ran for hours with a silent log).

## Goals

- One list of background tasks: core jobs (indexing, re-index, curation, translation),
  component jobs (maps download) and the index migration (`migrate-index` CLI).
- Each entry: kind, title, state, progress (done/total, percent), ETA in seconds.
- Status page section "Background tasks", refreshed every 5 s.
- The operations assistant reads the same list (`ops_jobs`, read only).
- `migrate-index` logs a progress line every 1 % with the ETA.

## Non-goals

- Cancelling tasks from the list. History beyond 24 h.

## Approach

- `GET /ops/jobs` (operations access) → `{"jobs": [Task…]}`; running first, then finished
  in the last 24 h, newest first.
- Core jobs: from `IngestService` (state, `articles_done/total` or `files_done/total`,
  `elapsed_secs`, `eta_secs` — already computed).
- Components: the core keeps the last `progress` / `done` / `failed` event per component
  (bus) and shows it as a task `component:<id>`; `done`/`failed` end it.
- Migration: `migrate-index` writes `<index dir>/migrate.progress.json` after every batch
  (collection, done, total, percent, ETA, updated time); the core reads it; a file older
  than 10 min while not finished is shown as "stalled".
- Rejected: a shared task registry crate (more code, no new behaviour); polling the
  components' APIs (the events already exist).

## Left to the builder

Exact texts (locale catalogs en/ru), layout of the section.
