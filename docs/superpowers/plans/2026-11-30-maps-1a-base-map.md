# Maps 1a — land base map as a component — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The user picks regions in the Geofabrik tree and a max zoom, sees a size estimate, confirms; the component `rustmad-maps` cuts each region from the VersaTiles planet into its own PMTiles file with live progress and shows the offline map under the menu item "Maps" — installed the same way in Docker, local and FreeBSD modes.

**Architecture:** New crate `rustmad-maps` (binary, config `maps.toml`) is a component under contract v1 (`docs/component-contract.md`): presence over the user's existing MQTT broker, pages/static/public/API/MCP behind the core at `/c/maps/…`. Extraction runs the `versatiles` CLI in its own process group (new shared crate `rustmad-proc`, moved out of the core). Tiles are read with the `pmtiles` crate and served from the contract `public` prefix. Progress goes out as MQTT events (→ SSE in the browser) and in `GET /api/state`.

**Tech Stack:** Rust (axum 0.8, tokio, reqwest 0.12, serde, thiserror), `pmtiles` (read), `rustmad-component`, `rustmad-proc`, CLI `versatiles` (`cargo install --locked versatiles`), MapLibre GL JS 4.x, VersaTiles style/fonts/sprites (all served locally).

**Spec:** `docs/superpowers/specs/2026-11-30-maps-design.md` — sections 5, 6.1, 6.2, 7.

## Global Constraints

- Maps are a component: no map code in `rustmad-core`. The core only gets nginx/test changes needed by the contract.
- Same install in every mode; the installer asks for the existing broker: host, port (default 1883), user (default `rustmad`), password (dialog or env `MQTT_PASSWORD`, never a flag, never printed). No broker answer → `maps` is not installed, with a message.
- Component token ≥ 32 characters, constant-time compare, never logged; `/health` open.
- Listen default `0.0.0.0:8096`. Config path: first argument or `RUSTMAD_MAPS_CONFIG`, default `/usr/local/etc/rustmad/maps.toml`.
- Data dir layout: `catalog.json`, `selection.json`, `state.json`, `tiles/<region>.pmtiles`, `assets/`. Defaults: FreeBSD `/var/db/rustmad-maps`; Docker/local `<install dir>/data/maps` (Docker: bind mount).
- Max zoom 10…14, default 14.
- Downloads only after `confirm: true`. Internet only during preparation.
- No external CDNs: MapLibre, style, fonts, sprites served from `/c/maps/public/assets/…`.
- Attribution on the map: "© OpenStreetMap contributors, VersaTiles".
- Long tasks report progress: regions done/total, bytes done/total, percent, ETA (seconds).
- Menu key `m`. UI texts in locale catalogs (`en`, `ru`), language from `Presence::lang()`.
- English code comments and docs; Russian copies in `docs/ru/`.
- Test regions: small ones (Liechtenstein, Monaco). No home-network data in the repo.
- After every task: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `sh installer/tests/run.sh`.

## Review Focus

1. Geofabrik catalog has a link outside `https://download.geofabrik.de/` or a region without a bounding box → that region is dropped, the rest loads. Test in Task 3.
2. Not enough disk space → refusal before any download with `need`/`free` in bytes. Test in Task 4.
3. Restart during a cut → `interrupted`; resume cuts only unfinished regions; the temp file is gone. Test in Task 6.
4. New selection or download while a job runs → 409, job unaffected; deselected region file removed only after success. Test in Task 6.
5. No tile in any file / no files / broken PMTiles → 204 or 404, never 500; broken file logged and skipped. Test in Task 5.

---

### Task 1: VersaTiles spike (no code kept)

**Files:**
- Create: `docs/maps-spike-versatiles.md`

- [ ] **Step 1:** In the build jail (FreeBSD) and in a `rust:1-bookworm` container: `cargo install --locked versatiles`. Record version, build time, errors. Build fails on FreeBSD → stop and report (fallback: tilemaker, spec 6.2).
- [ ] **Step 2:** Find the planet file on `download.versatiles.org`; `versatiles probe <url>` → tile schema (expect Shortbread), format, compression, zoom range. Record URL and build date.
- [ ] **Step 3:** Cut Liechtenstein (bbox from Geofabrik `index-v1.json`, id `liechtenstein`) at max zoom 10, 12, 14: exact flags from `--help`, time, file size. Same for Monaco. Derive `ratio[z]` = bytes per km² of bbox area.
- [ ] **Step 4:** Find style, glyphs, sprites for the schema (`versatiles-style`, `versatiles-fonts`): release URLs, sha256, licences, a dark style. Check offline in MapLibre against the cut file, no external requests.
- [ ] **Step 5:** Interrupt a cut (SIGTERM): what stays on disk; rerun into the same path. Does the CLI print progress on stderr? Record the format.
- [ ] **Step 6:** Write the doc (all values above, `Content-Encoding` of tiles). Commit `docs(maps): VersaTiles spike — flags, planet URL, size ratios, style assets`.

### Task 2: Crates `rustmad-proc` and `rustmad-maps` skeleton

**Files:**
- Modify: `Cargo.toml` (members + `crates/rustmad-proc`, `crates/rustmad-maps`)
- Create: `crates/rustmad-proc/{Cargo.toml,src/lib.rs}` (move `GroupKill` and `run` from `crates/rustmad-core/src/transcribe.rs`)
- Modify: `crates/rustmad-core/Cargo.toml`, `crates/rustmad-core/src/transcribe.rs` (`rustmad_proc::run`, `From<ProcError> for TranscribeError`)
- Create: `crates/rustmad-maps/{Cargo.toml,src/lib.rs,src/main.rs,src/config.rs,src/error.rs,src/manifest.rs,src/http.rs}`, `crates/rustmad-maps/locales/{en,ru}.toml`
- Test: `crates/rustmad-maps/tests/{config.rs,health.rs,manifest.rs}`; existing `crates/rustmad-core/tests/transcribe.rs` unchanged

**Interfaces:**
- Produces:
  - `rustmad_proc::run(program: &Path, args: &[&OsStr], timeout: Option<Duration>) -> Result<(), ProcError>`; `rustmad_proc::spawn_group(program: &Path, args: &[&OsStr]) -> Result<GroupChild, ProcError>` (`GroupChild::wait(self) -> Result<(), ProcError>`, `GroupChild::kill(&mut self)`; drop kills the group); `pub enum ProcError { Missing(String), Failed { program: String, stderr: String }, Timeout(u64), Io(String) }`.
  - `rustmad_maps::config::Config { listen: String, base_url: String, token: String, dir: PathBuf, catalog_url: String, versatiles: PathBuf, planet_url: String, ratio: BTreeMap<u8, f64>, mqtt: Option<rustmad_component::presence::MqttCfg> }`, `Config::load(path: &Path) -> Result<Config, MapsError>`. Defaults: listen as above, `base_url = "http://<listen>"`, `catalog_url = "https://download.geofabrik.de/index-v1.json"`, `versatiles = "versatiles"` (PATH), `planet_url` and `ratio` from the spike doc.
  - `rustmad_maps::error::MapsError { Invalid(String), Io(String), Http(String), Busy, Extract(String), NoSpace { need: u64, free: u64 } }` with `IntoResponse` (Invalid→400, Busy→409, NoSpace→507, others→500 with `{"error": …}`).
  - `rustmad_maps::manifest::manifest(base_url: &str) -> Manifest` — id `maps`, name `Maps`, menu `[{label "Maps", path "/", key "m", order 10}]`, `ui {pages "/ui", static "/static"}`, `mcp {path "/mcp"}`, events `[progress, done, failed]`, public `/public`.
  - `rustmad_maps::http::router(state: Arc<AppState>) -> Router` wrapped by `rustmad_component::auth::require_token(…, "/health")`.

- [ ] **Step 1: Tests.** `config.rs`: `token_required_and_long` (missing → error; 31 chars → error); `defaults_applied` (only `token` set → listen `0.0.0.0:8096`, `max` ratio keys 10..=14 present). `health.rs`: `health_open_api_needs_token` (`/health` 200; `/api/state` no token 401, wrong token 401, right 200). `manifest.rs`: `manifest_passes_contract_parser` (`rustmad_component::manifest::parse(serde_json::to_vec(&manifest(url)))` is Ok, key `m`, public `/public`).
- [ ] **Step 2:** `cargo test -p rustmad-maps` → FAIL (crate missing).
- [ ] **Step 3:** Implement. `main.rs`: load config, start presence if `mqtt` is set (else log "no broker: not visible in the core menu"), serve router, on SIGTERM `presence.shutdown()`.
- [ ] **Step 4:** `cargo test --workspace` → PASS (including the core transcribe tests, e.g. `timeout_kills_grandchildren`).
- [ ] **Step 5:** Commit `feat(maps): crates rustmad-proc (process-group runner, moved from core) and rustmad-maps component skeleton`.

### Task 3: Geofabrik catalog and region tree

**Files:**
- Create: `crates/rustmad-maps/src/catalog.rs`
- Test: `crates/rustmad-maps/tests/catalog.rs`, fixture `crates/rustmad-maps/tests/fixtures/geofabrik-mini.json` (europe → liechtenstein, monaco; one region with a foreign URL; one without geometry)

**Interfaces:**
- Produces: `pub struct Region { id: String, parent: Option<String>, name: String, pbf_url: String, bbox: [f64; 4] /* w,s,e,n */ }`; `pub fn parse_index(raw: &[u8]) -> Result<Vec<Region>, MapsError>`; `pub struct TreeNode { id: String, name: String, children: Vec<TreeNode> }`; `pub fn tree(regions: &[Region]) -> Vec<TreeNode>`; `pub fn expand(regions: &[Region], picked: &[String]) -> Vec<String>` (a parent → all leaf descendants, sorted, unique); `pub async fn refresh(cfg: &Config) -> Result<usize, MapsError>` (download to `catalog.json.tmp`, parse, rename).

- [ ] **Step 1: Tests.** `drops_foreign_urls_and_missing_bbox` (fixture → only valid regions; count exact); `bbox_from_geometry` (liechtenstein bbox within `[9.4,47.0,9.7,47.3]`); `tree_nests_children`; `expand_parent_to_leaves` (`["europe"]` → `["liechtenstein","monaco"]`); `refresh_keeps_old_on_bad_download` (local axum server returns garbage → error, old `catalog.json` unchanged).
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement (bbox = min/max over all polygon coordinates). **Step 4:** Run → PASS.
- [ ] **Step 5:** Commit `feat(maps): Geofabrik catalog — region tree, bbox, validated download links`.

### Task 4: Selection, estimate, disk check

**Files:**
- Create: `crates/rustmad-maps/src/estimate.rs`, `crates/rustmad-maps/src/selection.rs`
- Test: `crates/rustmad-maps/tests/estimate.rs`

**Interfaces:**
- Produces: `pub fn bbox_km2(b: [f64; 4]) -> f64`; `pub fn estimate(regions: &[&Region], max_zoom: u8, ratio: &BTreeMap<u8, f64>) -> u64`; `pub fn check_space(need: u64, free: u64) -> Result<(), MapsError>` (margin 10 %: `free < need * 11 / 10` → `NoSpace`); `pub fn free_bytes(dir: &Path) -> Result<u64, MapsError>` (`fs4`/`statvfs`); `pub struct Selection { regions: Vec<String>, max_zoom: u8 }` saved as `selection.json`; `Selection::validate(&self, catalog: &[Region]) -> Result<(), MapsError>` (unknown id or zoom outside 10..=14 → `Invalid`).

- [ ] **Step 1: Tests.** `estimate_scales_with_zoom` (z14 > z12 > z10 for the same region); `estimate_sums_regions`; `no_space_refused_with_numbers` (`check_space(100, 105)` → `NoSpace{need:100, free:105}`); `zoom_out_of_range_invalid` (9 and 15).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(maps): selection, size estimate from measured ratios, disk-space check`.

### Task 5: Tile store and public serving

**Files:**
- Create: `crates/rustmad-maps/src/tiles.rs`
- Modify: `crates/rustmad-maps/src/http.rs` (`GET /public/tiles/{z}/{x}/{y}`, `GET /public/assets/{*path}`)
- Test: `crates/rustmad-maps/tests/tiles.rs` (fixtures: two tiny PMTiles written in the test with the `pmtiles` writer, one corrupt file)

**Interfaces:**
- Produces: `pub struct TileStore`; `TileStore::open(dir: &Path) -> TileStore` (opens every `tiles/*.pmtiles`, logs and skips broken ones); `TileStore::get(&self, z: u8, x: u32, y: u32) -> Option<Bytes>` (first file that has the tile); `TileStore::reload(&self)` (after a job). Response headers: `Content-Type: application/x-protobuf`, `Content-Encoding` from the spike, `Cache-Control: public, max-age=86400`.

- [ ] **Step 1: Tests.** `tile_from_second_file`; `missing_tile_204`; `no_files_204`; `corrupt_file_skipped_not_500`; `assets_no_traversal` (`/public/assets/../maps.toml` → 400/404, never file content).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(maps): PMTiles store — tiles from the first file that has them, 204 for missing, broken files skipped`.

### Task 6: Download job with progress, resume, 409

**Files:**
- Create: `crates/rustmad-maps/src/job.rs`, `crates/rustmad-maps/src/progress.rs`
- Test: `crates/rustmad-maps/tests/job.rs`, `crates/rustmad-maps/tests/progress.rs` (fake `versatiles`: a shell script in a temp dir that writes N bytes slowly to its output arg, or fails, or sleeps)

**Interfaces:**
- Consumes: Tasks 2–5.
- Produces:
  - `pub enum JobState { Idle, Running, Interrupted, Done, Failed(String) }`; `pub struct RegionState { id: String, status: "pending"|"running"|"done"|"failed", bytes: u64, expected: u64 }`; `pub struct Snapshot { state, regions: Vec<RegionState>, progress: Progress }` saved as `state.json`.
  - `pub struct Progress { regions_done: usize, regions_total: usize, bytes_done: u64, bytes_total: u64, percent: f32, eta_secs: Option<u64> }`; `pub fn progress(started: Instant, now: Instant, done: u64, total: u64, …) -> Progress` (ETA = elapsed × (total − done) / done; `None` while done = 0).
  - `pub struct Jobs`; `Jobs::start(&self, sel: Selection, confirm: bool) -> Result<(), MapsError>` (not confirmed → `Invalid("confirm")`; running → `Busy`; space check first); `Jobs::resume(&self) -> Result<(), MapsError>`; `Jobs::snapshot(&self) -> Snapshot`; on boot `Jobs::recover(dir)` turns `Running` into `Interrupted` and deletes `tiles/*.pmtiles.tmp`.
  - Cut command: `versatiles convert --bbox <w,s,e,n> --max-zoom <z> <planet_url> tiles/<id>.pmtiles.tmp`, then rename. Bytes done = size of the `.tmp` file polled every 2 s; expected = per-region estimate.
  - Events (via `Presence::publish_event`, no-op without broker): `progress` every 2 s with `Progress` + current region; `done`; `failed` with reason.
  - After success: delete files of regions not in the selection; `TileStore::reload`.

- [ ] **Step 1: Tests.** `progress.rs`: `eta_from_rate` (half done after 10 s → 10 s), `eta_none_at_start`, `percent_capped_100`. `job.rs`: `unconfirmed_rejected`; `second_start_409_job_continues`; `restart_marks_interrupted_and_removes_tmp`; `resume_cuts_only_unfinished` (fake CLI counts calls); `deselected_file_removed_only_after_success` (file present while running, gone after done); `cli_failure_sets_failed_with_stderr`; `progress_events_published` (capture via a test sink trait `EventSink`).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(maps): download job — per-region cuts, progress with ETA over events and state, resume, 409 while busy`.

### Task 7: API and MCP tools

**Files:**
- Modify: `crates/rustmad-maps/src/http.rs`
- Create: `crates/rustmad-maps/src/mcp.rs`
- Test: `crates/rustmad-maps/tests/api.rs`, `crates/rustmad-maps/tests/mcp.rs`

**Interfaces:**
- Produces API (all behind the token): `GET /api/catalog` (tree), `POST /api/catalog/refresh` (202), `GET /api/selection`, `PUT /api/selection` (`Selection`, 409 while running), `POST /api/estimate` (`Selection` → `{bytes, free}`), `POST /api/download` (`{confirm: true}` → 202), `POST /api/resume` (202), `GET /api/state` (`Snapshot`).
- MCP (`rustmad_component::mcp::Server`): read `regions` (`{query?: string}` → short text list: id, name, selected, status; ≤ 50 lines), read `job` (progress line); write `select` (`{regions: [id], max_zoom}`), write `download` (`{}` → starts with confirm, because the core already got a human confirmation). Core names: `maps_regions`, `maps_job`, `maps_select`, `maps_download`.

- [ ] **Step 1: Tests.** `api.rs`: `estimate_returns_bytes_and_free`; `download_without_confirm_400`; `selection_put_while_running_409`; `state_has_progress_fields`. `mcp.rs`: `tools_list_read_only_hints` (regions/job true, select/download false); `regions_answer_is_short` (≤ 50 lines on the full fixture).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(maps): REST API and MCP tools (read: regions, job; write: select, download)`.

### Task 8: Maps page, assets, end-to-end through the core

**Files:**
- Create: `crates/rustmad-maps/src/ui.rs`, `crates/rustmad-maps/static/{maps.js,maps.css}`, `crates/rustmad-maps/src/assets.rs`
- Modify: `crates/rustmad-maps/src/main.rs` (subcommand `fetch-assets`)
- Test: `crates/rustmad-maps/tests/ui.rs`, `crates/rustmad-maps/tests/assets.rs`, `crates/rustmad-core/tests/components_maps_e2e.rs` (pattern of `components_e2e.rs`)

**Interfaces:**
- Produces: page fragment `GET /ui/` (three parts: region tree with check boxes + zoom select + estimate + "Download" with confirm dialog; progress bar fed by `EventSource("/c/maps/events")` with fallback poll of `/c/maps/api/state` every 5 s; map `<div id="map">`); scripts only as files; texts from `locales/{en,ru}.toml` by `Presence::lang()`.
- `rustmad-maps fetch-assets <config>`: downloads MapLibre JS/CSS, style (light + dark), glyphs, sprites from the URLs pinned in `src/assets.rs` (from the spike), verifies sha256, unpacks into `<dir>/assets/`; rewrites style URLs to `/c/maps/public/…`. Idempotent: present and matching → skip.

- [ ] **Step 1: Tests.** `ui.rs`: `fragment_has_no_inline_script`, `fragment_texts_follow_lang` (ru vs en). `assets.rs`: `bad_sha_rejected_nothing_written`, `style_urls_rewritten_to_public`. `components_maps_e2e.rs` (broker + core + maps, like `components_e2e.rs`; `#[ignore]` if no `mosquitto` binary): menu has "Maps" key `m`; `/c/maps/public/tiles/0/0/0` → 200 or 204 without cookie; `/c/maps/api/state` without cookie → 401 from the core; tool `maps_regions` is in `/mcp`, `maps_download` only in `/mcp/ops`.
- [ ] **Step 2–4:** FAIL → implement → PASS. Manual check: open the page, select Liechtenstein z12, watch the bar, see the map.
- [ ] **Step 5:** Commit `feat(maps): Maps page — region tree, estimate, live progress bar, offline MapLibre map; fetch-assets`.

### Task 9: `rustmad-install` — MQTT, component `maps` in Docker and local modes

**Files:**
- Modify: `crates/rustmad-install/src/{answers.rs,prompt.rs,config.rs,compose.rs,local.rs,main.rs}`, `crates/rustmad-install/locales/*.toml`
- Create: `crates/rustmad-install/src/components.rs`, `deploy/docker/maps.Dockerfile`
- Test: `crates/rustmad-install/tests/{answers.rs,compose.rs,local.rs,render.rs,docker_files.rs}` (extend)

**Interfaces:**
- Produces: `Flags`/`Answers` gain `mqtt: Option<MqttAnswer { host: String, port: u16, user: String }>` (password only from env `MQTT_PASSWORD` or a hidden prompt, kept outside `Answers` and never printed) and `components: Vec<String>` (`--components=maps`, `--mqtt-host=`, `--mqtt-port=`, `--mqtt-user=`); `components::render_registry(a, previous: Option<&str>) -> String` (`components.toml`, keeps an existing token); `components::render_maps_toml(a, token, mqtt_password) -> String` (mode 600); `render_config` writes `[mqtt]` when set.
- Docker: service `maps` (build `deploy/docker/maps.Dockerfile` — builder stage `cargo install --locked versatiles` + `cargo build -p rustmad-maps`; runtime runs `fetch-assets` then the service), bind mount `<dir>/data/maps`, `maps.toml` mounted read-only, port not published (core reaches `http://maps:8096`); `build_services` adds `maps`.
- Local: `Spec { name: "maps", … }` after `cargo install --locked versatiles --root <dir>` and `cargo build --release -p rustmad-maps`; data `<dir>/data/maps`; base_url `http://127.0.0.1:8096`.
- Rule: `components` non-empty and `mqtt` empty → error text `components need an MQTT broker: give --mqtt-host` (catalog key), nothing written.

- [ ] **Step 1: Tests.** `maps_without_mqtt_refused`; `compose_has_maps_bind_mount_and_no_port`; `registry_keeps_token_on_rerun`; `maps_toml_has_no_password_in_answers_debug` (`format!("{:?}", answers)` has no password); `local_specs_include_maps`; `maps_dockerfile_installs_versatiles`; `mqtt_password_never_a_flag` (`--mqtt-password=x` → unknown flag error).
- [ ] **Step 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(install): existing MQTT broker and the maps component in Docker and local modes`.

### Task 10: FreeBSD installer and proxy

**Files:**
- Create: `deploy/rustmad-maps/freebsd/{provision.sh,rustmad_maps.rc,README.md}`
- Modify: `installer/install.sh` (service `maps` in the checklist; needs `--mqtt-host`), `installer/lib/components.sh` (reuse `component_register`), `deploy/proxy/freebsd/nginx.conf` (location `^~ /c/maps/public/` with `burst=400`)
- Test: `installer/tests/test-components.sh`, `installer/tests/test-templates.sh` (extend)

- [ ] **Step 1: Tests.** `maps` selected without MQTT host → exit non-zero with the message; provision template renders `maps.toml` mode 600 and registers `maps` in `components.toml`; nginx has the tile location with the larger burst.
- [ ] **Step 2–4:** FAIL → implement → PASS (`sh installer/tests/run.sh` ALL OK).
- [ ] **Step 5:** Commit `feat(installer): maps component jail on FreeBSD; larger nginx burst for tiles`.

### Task 11: Docs and end-to-end check

**Files:**
- Modify: `README.md` (Maps in "What it does", example prompts `Which map regions are downloaded?`, `Download maps of Monaco up to zoom 14.`), `docs/install.md` (MQTT questions, `--components=maps`, disk sizes), `ROADMAP.md` (1a ✅ when checked, 1b/2/… 📋), `docs/component-contract.md` (note: `maps` is the reference component for `public`), Russian copies in `docs/ru/`.

- [ ] **Step 1:** Docker e2e on Rancher Desktop: install with `--components=maps` and the user's broker; select Monaco z12; watch progress; map renders; assistant answers `maps_regions`. Record results in the commit message.
- [ ] **Step 2:** Commit `docs(maps): install, usage, roadmap; e2e on Docker`.
- [ ] **Step 3:** Live FreeBSD deploy only after the user's consent (jail via Sylve only).
