# Maps graph build within a memory budget — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The routing graph build uses about half the memory, runs in a child process with a hard limit, and a failure says why.

**Architecture:** `graph::build` switches from hash maps to sorted dense arrays (same output). A new subcommand `rustmad-maps build-graph` does read → CCH order → save under `RLIMIT_AS`; the job's graph phase spawns it, checks an estimate first, maps the exit to a reason, then loads the saved graph.

**Tech Stack:** Rust, osmpbf, cch, tokio::process, libc (setrlimit).

**Spec:** `docs/superpowers/specs/2026-12-04-maps-graph-memory-design.md`

## Global Constraints

- Saved graph files stay byte-identical for the same input (FORMAT_VERSION stays 2).
- Default limit: 75 % of physical memory; config key `graph_memory_gb` (float, optional).
- Reason text: `not enough memory for the routing graph (limit {L:.1} GB, estimated need ~{N:.1} GB)`.
- Installer: `graph_memory_gb` = 90 % of the jail memory limit.
- No new dependency except `libc = "0.2"` (already in Cargo.lock).

## Review Focus

- An abort inside the child (SIGABRT, exit by signal) must become the memory reason, not a generic error.
- `graph_memory_gb` absent on an old `maps.toml` (deny_unknown_fields) must still load.
- Interrupt/stop of the service during the build must not leave an orphan child (kill on drop).
- A region list whose PBFs repeat nodes across extracts (border nodes) must still merge (test `two_regions_share_border_node`).
- `u32` indices: more than 4 G refs must fail with an error, not wrap.

---

### Task 1: Dense build (approach A)

**Files:** Modify `crates/rustmad-maps/src/graph.rs:213-434` (`Arc`, `build`); Create `crates/rustmad-maps/examples/graph_mem.rs` (the probe, kept as a tool); Test `crates/rustmad-maps/tests/graph.rs`.

**Interfaces:** Produces: `build` with the same signature and output.

- [ ] Step 1: Baseline. Build the probe on the OLD code; run on `slovakia.osm.pbf` with output dir `/tmp/graph_old`; keep the peak numbers.
- [ ] Step 2: Add test `node_pass_reports_progress`: `build` with a progress closure collecting values; assert some value strictly between 0.4 and 0.7 is reported when the node pass has ≥ 2 nodes. Run → FAIL.
- [ ] Step 3: Rewrite `build`: road filter before way dedupe (`HashSet` of road ids only); flat `refs: Vec<i64>` + per-road range; `ids` = sorted dedup copy; `uses: Vec<u8>` by binary search; refs → `Vec<u32>` (error/panic message if `ids.len() > u32::MAX`); node pass: binary search, `lat/lon: Vec<f32>` with NaN, barriers `HashMap<u32,u8>`, progress 0.4→0.7 by node count fraction (call at most every 1 %); split with `node_of: Vec<u32>` (`u32::MAX` none) and arcs `{tail, head, len, name, title, class, flags, speed, start: u32, end: u32, rev: bool}`; stable sort by tail; CSR with pre-sized vectors (`geom` total known before emit); geometry from `lat/lon` over `refs[start..=end]`, reversed when `rev`. Note: `build` gets nodes possibly repeated across extracts — keep the first coordinate (as today).
- [ ] Step 4: `cargo test -p rustmad-maps --test graph --test route --test route_api` → all PASS.
- [ ] Step 5: Probe on Slovakia with output `/tmp/graph_new`; `cmp` every file in `graph/` old vs new → identical. Record new peak; factor = peak / PBF bytes.
- [ ] Step 6: Commit `perf(maps): dense graph build — sorted arrays, no per-arc geometry; node pass progress`.

### Task 2: `build-graph` child subcommand

**Files:** Modify `crates/rustmad-maps/src/main.rs`, `crates/rustmad-maps/Cargo.toml`; Create `crates/rustmad-maps/src/buildproc.rs` (+ `pub mod` in lib.rs); Test `crates/rustmad-maps/tests/buildproc.rs`.

**Interfaces:** Produces:
- `pub fn run_child(args: &[OsString]) -> i32` — parses `--mem-limit <bytes> --out <dir> <pbf>...`, sets `RLIMIT_AS`, prints `progress <f>` lines, builds, `Router::new(g, None)`, `graph::save(.., out)`; returns exit code.
- `pub enum BuildError { Memory, Failed(String) }` and `pub fn classify(status: ExitStatus, stderr: &str) -> Result<(), BuildError>` — signal or stderr containing `memory allocation` → `Memory`; non-zero → `Failed(last stderr line)`.

- [ ] Step 1: Tests: `classify` on exit-0 → Ok; signal 6 (via `ExitStatusExt::from_raw(6)`) → Memory; code 1 with stderr "memory allocation of 8 bytes failed" → Memory; code 1 "bad pbf" → Failed("bad pbf"). Run → FAIL.
- [ ] Step 2: Implement `classify`; tests PASS.
- [ ] Step 3: Test (integration, `CARGO_BIN_EXE_rustmad-maps`): `build-graph --mem-limit 4294967296 --out <tmp> tests/fixtures/<small>.osm.pbf` → exit 0 and `graph::load(tmp)` Ok; with `--mem-limit 1048576` → `classify` gives Memory. Run → FAIL.
- [ ] Step 4: Implement `run_child`, wire `main.rs` (`build-graph` first argument). PASS.
- [ ] Step 5: Commit `feat(maps): build-graph child process with a memory limit`.

### Task 3: Limit, estimate and the job's graph phase

**Files:** Modify `crates/rustmad-maps/src/config.rs` (`graph_memory_gb: Option<f64>`), `crates/rustmad-maps/src/buildproc.rs` (`physical_memory() -> u64`, `limit_bytes(cfg) -> u64`, `estimate(pbf_bytes) -> u64` with the Task 1 factor + 25 % margin), `crates/rustmad-maps/src/job.rs:624-655`; Test `tests/config.rs`, `tests/buildproc.rs`, `tests/job.rs`.

**Interfaces:** Consumes Task 2. Produces the job behavior: `need > limit` → `Failed(reason)` with the Global Constraints text, no spawn; child Memory → same text; success → load + swap router.

- [ ] Step 1: Tests: config without the key loads (None) and with `graph_memory_gb = 3.5` → Some(3.5); `limit_bytes` uses the key, else 75 % of `physical_memory()` (> 0); job test with the seam replaced by a pre-check: a config limit of 0.001 GB and a non-empty PBF → state `failed` with reason starting `not enough memory for the routing graph`. Run → FAIL.
- [ ] Step 2: Implement; the graph phase spawns `std::env::current_exe()` `build-graph` via `tokio::process::Command` with `kill_on_drop(true)`, reads stdout lines for progress (`report_phase("graph", ..)`), collects stderr (last 20 lines), `classify`; on Ok: `graph::load` + `Router::new(g, Some(order))` + blockages, swap. The seam `graph_build` keeps priority for tests.
- [ ] Step 3: `cargo test -p rustmad-maps` → all PASS; `cargo clippy -p rustmad-maps --all-targets -- -D warnings` clean.
- [ ] Step 4: Commit `feat(maps): graph build in a child process; memory estimate and reason`.

### Task 4: Installer writes the limit; docs

**Files:** Modify `installer/install.sh` (`install_maps`: `graph_memory_gb` from `SYLVE_MEMORY`, else omitted), `installer/tests/test-install.sh` (maps.toml contains `graph_memory_gb = 1.8` with `SYLVE_MEMORY=2147483648`), `docs/` maps page (memory note).

- [ ] Step 1: Installer test → FAIL; implement (awk: bytes × 0.9 / 2^30, one decimal); PASS; shellcheck clean.
- [ ] Step 2: Docs: maps README/install note — graph memory ≈ factor × PBF size; set `graph_memory_gb`.
- [ ] Step 3: Commit `feat(installer): maps graph memory limit from the jail limit; docs`.
