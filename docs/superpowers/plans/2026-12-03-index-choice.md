# Index Backend Choice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The user chooses the search index (disk or Qdrant) at install time and can change it later through a migration in either direction, without re-embedding.

**Architecture:** The core already has both backends (`[index] backend`) and `migrate-index --from-qdrant`. This plan adds an automatic `nprobe`, a catch-up pass for a finished migration, the reverse direction `--to-qdrant`, a `--switch` flag that writes `[index] backend` after the gate passes, an `--index` choice in both installers, and a read-only line on the settings page.

**Tech Stack:** Rust (rustmad-core, rustmad-install), POSIX sh (installer/), redb + tantivy (disk index), Qdrant HTTP API.

**Spec:** `docs/superpowers/specs/2026-12-03-index-choice-design.md`

Worktree: `/home/estatic/Documents/Projects/rust/rustmad-index`, branch `index-choice` from `github/main` (spec and `check-index` already cherry-picked: d603c7c, e294ae1).

## Global Constraints

- Docs and installer messages in English; Russian docs in `docs/ru/` (repo rule). Core report lines of `migrate-index` stay in the current style (Russian), as today.
- No re-embedding in any migration direction.
- Gate: recall@10 ≥ `RECALL_GATE` (0.9). Gate fails → no switch, old index kept.
- Default `nprobe` = max(16, groups / 32); `[index] nprobe` overrides.
- Tokens and secrets never in argv or output.
- FreeBSD jails only through the Sylve backend driver (installer already does this).
- Code goes to GitHub (`github` remote); do not push without the user's word.

## Review Focus

1. A catch-up run interrupted midway, then run again → finishes, no duplicate or lost points (test in Task 2).
2. `--to-qdrant` into a Qdrant that still has the old pre-migration collection → result equals the disk index: extra Qdrant points deleted, changed payloads overwritten (test in Task 3).
3. `--switch` on a config without an `[index]` section, and on one with `backend = "qdrant"` and other keys → only the backend line changes, comments and other keys kept (test in Task 4).
4. Installer `--index=disk` on a host where a Qdrant jail exists → the jail is not removed; report says it is unused (test in Task 5).
5. Gate fails during `--switch` → config file byte-identical to before (test in Task 4).

---

### Task 1: Automatic nprobe

**Files:**
- Modify: `crates/rustmad-core/src/config.rs` (`IndexCfg.nprobe: usize` → `Option<usize>`, default `None`; env/TOML parse accepts a number)
- Modify: `crates/rustmad-core/src/index/mod.rs` (`DiskIndex::open(dir, nprobe: Option<usize>)`; search uses `nprobe.unwrap_or_else(|| auto_nprobe(col.nlist()))`)
- Modify: `crates/rustmad-core/src/main.rs` (callers of `DiskIndex::open`)
- Test: `crates/rustmad-core/tests/index_disk.rs`, `crates/rustmad-core/tests/config.rs` (or the existing config test file)

**Interfaces:**
- Produces: `pub fn auto_nprobe(groups: usize) -> usize` in `src/index/mod.rs`; `DiskIndex::open(dir: PathBuf, nprobe: Option<usize>)`.

- [ ] **Step 1: Write failing tests**

```rust
#[test]
fn auto_nprobe_scales_with_groups() {
    assert_eq!(auto_nprobe(0), 16);
    assert_eq!(auto_nprobe(24), 16);
    assert_eq!(auto_nprobe(4096), 128);
    assert_eq!(auto_nprobe(8192), 256);
}
// config: no `nprobe` key → cfg.index.nprobe == None; `nprobe = 64` → Some(64).
```

- [ ] **Step 2:** `cargo test -p rustmad-core --test index_disk auto_nprobe` → FAIL (not defined).
- [ ] **Step 3:** Implement. Update every `DiskIndex::open(_, 16)` in tests to `Some(16)` (keeps their behavior).
- [ ] **Step 4:** `cargo test -p rustmad-core` → all pass.
- [ ] **Step 5:** Commit `feat(index): nprobe defaults to max(16, groups/32)`.

### Task 2: Catch-up for a finished `--from-qdrant` migration

**Files:**
- Modify: `crates/rustmad-core/src/index/migrate.rs` (`migrate_one`: when the saved state is `done`, run `catch_up`, then the gate)
- Modify: `crates/rustmad-core/src/qdrant.rs` (add `scroll_ids`), `crates/rustmad-core/src/index/mod.rs` + `collection.rs` (add `scroll_ids`, `contains`)
- Modify: `crates/rustmad-core/tests/common/fake_qdrant.rs` if `with_vector: false` / `with_payload: false` scroll is not supported
- Test: `crates/rustmad-core/tests/index_migrate.rs`

**Interfaces:**
- Produces:
  - `QdrantClient::scroll_ids(&self, name: &str, limit: u64, offset: Option<PointId>) -> Result<(Vec<PointId>, Option<PointId>), QdrantError>` (no vectors, no payload).
  - `DiskIndex::scroll_ids(&self, name: &str, after: Option<PointId>, limit: usize) -> Result<(Vec<PointId>, Option<PointId>), QdrantError>` (order of the `loc` table).
  - `DiskIndex::contains(&self, name: &str, ids: &[PointId]) -> Result<Vec<bool>, QdrantError>`.
  - `MigrateReport` gains `added: u64, removed: u64`.

Algorithm (streams, no full id set in memory):
1. Pass A: page through `qdrant.scroll_ids`; ids not in disk (`contains`) → `qdrant.get_vectors(name, &missing, using)` with payload → `disk.upsert`; update `state.truth` with `push_top` for the new vectors. Save the page offset in meta key `catchup_state` after each page (resume).
2. Pass B: page through `disk.scroll_ids`; ids for which `qdrant.get_points` returns nothing → `disk.delete_points`; remove them from `state.truth`.
3. Clear `catchup_state`; report line `migrate-index: {name}: догнано +{added}, −{removed}`.
The `MIGRATING` flag is set for the whole run (as today), so the core does not write to Qdrant meanwhile.

- [ ] **Step 1: Write failing tests**
  - `migrate_catch_up_adds_and_removes`: migrate (batch 100); then in Qdrant upsert 30 new points and delete 20 old ones; run `migrate` again → report `added == 30`, `removed == 20`; `disk.count == N + 10`; payloads of the new points equal Qdrant's; gate passes.
  - `migrate_catch_up_resumes`: as above with `fail_after_batches: Some(1)` applied to the catch-up page loop (batch 10) → Err; run again without the hook → same final state as the first test.
- [ ] **Step 2:** Run → FAIL (`added` field missing).
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p rustmad-core --test index_migrate` → pass.
- [ ] **Step 5:** Commit `feat(index): migrate-index catches up a finished migration`.

### Task 3: `migrate-index --to-qdrant`

**Files:**
- Create: `crates/rustmad-core/src/index/to_qdrant.rs`
- Modify: `crates/rustmad-core/src/index/mod.rs` (`pub mod to_qdrant`), `src/cli.rs` (`MigrateIndex { direction: Direction, collection, switch: bool, config }`), `src/main.rs`
- Test: `crates/rustmad-core/tests/index_to_qdrant.rs`, `crates/rustmad-core/tests/cli.rs`

**Interfaces:**
- Consumes: `DiskIndex::scroll_ids`, `DiskIndex::get_vectors` (returns dequantized int8 vectors), `QdrantClient::scroll_ids` (Task 2).
- Produces:
  - `pub enum Direction { FromQdrant, ToQdrant }` in `src/cli.rs`; exactly one of `--from-qdrant` / `--to-qdrant` is required.
  - `pub async fn to_qdrant(disk: &DiskIndex, qdrant: &QdrantClient, queries: &[String], embedder: &Embedder, only: Option<&str>, opts: &MigrateOptions, report: &mut dyn Write) -> Result<Vec<MigrateReport>, QdrantError>`.

Rules:
- Target collection created with the schema the core uses for that name (`library` hybrid with BM25 sparse vector, others as `QdrantClient::ensure_collection` decides today). Sparse vector per point = `lexical::doc_vector(text, &titles)` from the payload, exactly as `ingest.rs:652` builds it.
- Copy pages of `disk.scroll_ids` → `disk.get_vectors` → `qdrant.upsert` (upsert overwrites existing ids). Resume offset in disk meta key `to_qdrant_state`. Then delete Qdrant points that are not in the disk index (page through `qdrant.scroll_ids`, check `disk.contains`).
- Truth for the gate: exact top-10 over the dequantized vectors, collected while copying (`push_top`). Gate: `qdrant.search` recall@10 ≥ 0.9.
- `MIGRATING` flag in the disk dir for the whole run; removed when the gate fails (same as the other direction).
- Default collections: the core collections (same default as `--from-qdrant`, commit 0f867d2).

- [ ] **Step 1: Write failing tests**
  - `to_qdrant_copies_points_and_passes_gate`: disk index with 500 points (dim 4) in `library` → `to_qdrant` → FakeQdrant has 500 points, payloads equal, each sparse vector equals `doc_vector(text, titles)`, report `passed`.
  - `to_qdrant_overwrites_stale_collection`: FakeQdrant already has `library` with 50 extra ids and 10 changed payloads → after the run Qdrant ids == disk ids and payloads equal disk payloads.
  - `to_qdrant_resumes`: hook stop after 1 batch → Err; second run → same result as the first test.
  - cli: `migrate-index --to-qdrant --switch /c.toml` parses; `migrate-index` without a direction and with both directions → Err.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p rustmad-core --test index_to_qdrant --test cli --test index_migrate` → pass.
- [ ] **Step 5:** Commit `feat(index): migrate-index --to-qdrant without re-embedding`.

### Task 4: `--switch` writes `[index] backend`

**Files:**
- Modify: `crates/rustmad-core/src/config.rs` (add `set_index_backend`), `src/main.rs` (after all collections pass and `switch` is set, call it and print `migrate-index: backend = "<disk|qdrant>" записан в <path>; перезапустите ядро`)
- Test: `crates/rustmad-core/tests/config.rs` (or the existing config test file)

**Interfaces:**
- Produces: `pub fn set_index_backend(path: &Path, backend: IndexBackend) -> std::io::Result<()>` — line edit, not a TOML re-serialize: replace `backend = ...` inside `[index]`; add the key to an existing `[index]` section; append a new `[index]` section when there is none. Write to `<path>.new`, keep mode and owner, rename.

- [ ] **Step 1: Write failing tests**
  - `set_backend_appends_index_section`: file without `[index]`, with comments → result = original + `\n[index]\nbackend = "disk"\n`; `Config::load` gives `Disk`.
  - `set_backend_replaces_only_backend_line`: `[index]\nbackend = "qdrant"\ndir = "/x"\nnprobe = 64\n` + a later `[ui]` section → only the backend line changed; byte-compare the rest.
  - `set_backend_keeps_mode`: file mode 0o660 → still 0o660 (unix only).
  - `switch_not_written_when_gate_fails`: call `pub async fn run_migrate(config: &Path, direction: Direction, only: Option<&str>, switch: bool, out: &mut dyn Write) -> Result<bool, QdrantError>` (new, in `src/index/migrate.rs`; `main` only maps `Ok(true)` → exit 0) with a gate that fails (reuse the low-recall setup of `migrate_gate_fails_below_threshold`) → config file bytes unchanged.
- [ ] **Step 2:** Run → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p rustmad-core` → pass. `cargo clippy -p rustmad-core --all-targets -- -D warnings` clean.
- [ ] **Step 5:** Commit `feat(index): migrate-index --switch writes [index] backend`; update `docs/disk-index.md` and `docs/ru/disk-index.md` (catch-up, `--to-qdrant`, `--switch`, auto `nprobe`) in the same commit.

### Task 5: FreeBSD installer `--index=disk|qdrant`

**Files:**
- Modify: `installer/install.sh` (flag, dialog, service list, change on an existing install), `installer/lib/config.sh` (`config_write` writes `[index]`), `installer/README.md`, `docs/ru/installer/README.md`
- Test: `installer/tests/test-install.sh`, `installer/tests/test-config.sh` (mock backend)

Behavior:
- Flag `--index=disk|qdrant`. Without it: dialog radio "Search index:" `disk` "low memory, slower search (default)" / `qdrant` "fast search, needs several GB of RAM". With `--yes` and no flag: the value of `[index] backend` from the existing `rustmad.toml`, else `disk`.
- `disk`: `qdrant` is not in the service list and not required by `core`; `config_write` writes `[index]\nbackend = "disk"\ndir = "/var/db/rustmad/index"`; `qdrant_url` stays (config needs it) with the old value or `http://localhost:6333`.
- `qdrant`: as today (Qdrant jail, `QDRANT_URL`), `[index] backend = "qdrant"`.
- Existing install, chosen backend ≠ `[index] backend` in its `rustmad.toml`: confirm (dialog, or `--yes`), make sure the target exists (Qdrant jail provisioned for `qdrant`), then start detached in the core jail:
  `daemon -o /var/db/rustmad/migrate.log sh -c 'rustmad-core migrate-index --from-qdrant|--to-qdrant --switch <config> && service rustmad restart'` as user `rustmad`. Report line: `index      migration started; log /var/db/rustmad/migrate.log`. The installer does not wait (a migration of 8 M points takes days).
- An existing Qdrant jail is never removed by `--index=disk`; report line `qdrant     unused (index = disk); remove with: install.sh remove qdrant`.
- `status` prints `index: disk|qdrant` and `migration: running|not running` (process check in the core jail).

- [ ] **Step 1: Write failing tests** (mock backend, existing test helpers):
  - `--yes --index=disk --services=kiwix,core` → no qdrant provision call; config has `backend = "disk"`.
  - `--yes --services=qdrant,core` without `--index` on a fresh host → index `disk` (default); `qdrant` is provisioned because it is listed; report line says `unused (index = disk)`.
  - existing config `backend = "qdrant"`, run `--yes --index=disk` → mock records the `daemon ... migrate-index --from-qdrant --switch` command in the core env; config file not rewritten by the installer.
  - existing Qdrant env + `--index=disk` → no remove call.
- [ ] **Step 2:** `sh installer/tests/run.sh` → new tests FAIL.
- [ ] **Step 3:** Implement. Messages in English.
- [ ] **Step 4:** `sh installer/tests/run.sh` → all pass; `shellcheck installer/install.sh installer/lib/*.sh` clean.
- [ ] **Step 5:** Commit `feat(installer): choose the search index; migrate on change`.

### Task 6: rustmad-install (Docker, local) `--index=disk|qdrant`

**Files:**
- Modify: `crates/rustmad-install/src/answers.rs` (`pub index: IndexChoice`, `pub qdrant_url: Option<String>`), `src/prompt.rs`, `src/config.rs`, `src/compose.rs`, `src/main.rs`, `locales/en.toml`, `locales/ru.toml`, `docs/install.md`, `docs/ru/install.md`
- Test: `crates/rustmad-install/tests/{prompt,render,compose,local}.rs`

**Interfaces:**
- Produces: `pub enum IndexChoice { Disk, Qdrant }` in `answers.rs`, default `Disk`; flag `--index=disk|qdrant`; `--qdrant-url=URL`.

Behavior:
- Docker + `qdrant`: compose gets service `qdrant` (image `qdrant/qdrant:<tag>` as `const QDRANT_IMAGE` in `compose.rs`, tag = the Qdrant version on aaaei, read with `qdrant --version` there before writing the constant; volume `qdrant`; no published port); core `qdrant_url = "http://qdrant:6333"`, `[index] backend = "qdrant"`; `core` depends on `qdrant`.
- Local + `qdrant`: `--qdrant-url` required (the installer does not install Qdrant locally); prompt asks for it.
- `disk`: as today.
- Change on an existing install (previous `config.toml` has another backend): the installer does not run the migration; it prints the steps (start Qdrant when the target is Qdrant; `rustmad-core migrate-index --from-qdrant|--to-qdrant --switch <config>`; restart the core) and keeps the old backend in the written config.

- [ ] **Step 1: Write failing tests:** render for Docker+qdrant contains the `qdrant` service and `depends_on`; Docker+disk has no `qdrant` service; config text has the right `[index] backend`; local+qdrant without URL → prompt error; existing config with `qdrant` and choice `disk` → written backend stays `qdrant` and the step text is printed.
- [ ] **Step 2:** `cargo test -p rustmad-install` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p rustmad-install` → pass; clippy clean.
- [ ] **Step 5:** Commit `feat(install): choose the search index in Docker and local modes`.

### Task 7: Settings page shows the index

**Files:**
- Modify: `crates/rustmad-core/src/ui.rs` (settings view), `crates/rustmad-core/locales/{en,ru,pl,de}.toml`
- Test: the existing settings/UI test file in `crates/rustmad-core/tests/`

Behavior: one read-only row "Search index: disk (<dir>)" or "Search index: Qdrant (<url>)" and the hint "Change: run the installer with --index=disk|qdrant". pl and de get the English text.

- [ ] **Step 1:** Failing test: settings page HTML for a disk config contains the dir and `--index=`; for a Qdrant config contains the URL.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement. **Step 4:** `cargo test -p rustmad-core` → pass.
- [ ] **Step 5:** Commit `feat(ui): settings page shows the search index`.

### Task 8: Live run on aaael (needs the user's word at each marked step)

Not code. Do it after Tasks 1–4 are committed.

- [ ] Build `rustmad-core` on `aaaeo` from `git archive index-choice`; install as `/usr/local/bin/rustmad-core-check` in `aaael` (the service binary is not replaced).
- [ ] Run catch-up detached as user `rustmad`: `rustmad-core-check migrate-index --from-qdrant --collection library <config>` (no `--switch`); log `/var/db/rustmad/migrate.log`. While it runs, ingest answers 503 "идёт переезд индекса" — **ask the user before starting**.
- [ ] Read the report: `added`, `removed`, recall at the auto `nprobe` (128). Record in `HANDOFF.md` (rustmad-l).
- [ ] **Ask the user** to switch. On yes: back up `rustmad.toml` (`rustmad.toml.bak-pre-disk`) and `rustmad-core` (`rustmad-core.bak-pre-disk`), install the new binary, write `[index] backend = "disk"`, `service rustmad restart`, check status line `index` = disk and one chat search.
- [ ] Qdrant jail `aaaei` stays until the user decides (stop only through Sylve).
