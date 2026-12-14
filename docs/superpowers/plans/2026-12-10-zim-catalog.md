# ZIM Catalog Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On the Library tab the user picks a ZIM source, sees its books with sizes, ticks books and downloads them through the `fetch` queue into the core library.

**Architecture:** The core reads catalogs (Kiwix OPDS, HTML file folders, collections file), caches them, and serves an `/ops/zim/*` API and a panel in the Library tab. Downloads go to `rustmad-fetch` as requester `core`, with `dest = "library/<file>.zim"`; fetch writes into the core library folder through a shared folder (nullfs rw on jails, a shared volume in Docker, the same path in local mode). The fetch client moves from `rustmad-maps` to `rustmad-component` so core and maps share it.

**Tech Stack:** Rust (axum, reqwest, quick-xml as already used by `library.rs`, serde, fs4), plain JS in `static/ops.js`, POSIX sh installer.

**Spec:** `rustmad-l/docs/superpowers/specs/2026-12-10-zim-catalog-design.md`

**Code worktree:** new branch `zim-catalog` from `mesh-bbs` HEAD in a new git worktree (never switch branches in a shared checkout). Docs (this plan, spec) stay in `rustmad-l`, branch `phase-l`.

## Global Constraints

- UI texts in `en` (default) and `ru`; ASD-STE100 style in Russian texts.
- Only admin (core token) may download, cancel, add or delete a source. Reading the catalog needs the same auth as the Library tab.
- Source URL: `http://` or `https://` only. ZIM file name: `^[A-Za-z0-9._-]+\.zim$`, no `/`, no `..`.
- Space rule: sum of selected sizes + 1 GiB (1_073_741_824 bytes) < free space of the library folder; otherwise refuse and report the shortfall in bytes.
- Catalog cache TTL 24 h; network request limit 60 s; the panel works from cache without network.
- Default Kiwix catalog: `https://library.kiwix.org/catalog/v2/entries`. Default mirror `https://download.kiwix.org/`; built-in mirrors: `https://mirrors.dotsrc.org/kiwix/`, `https://ftp.fau.de/kiwix/`, `https://mirror.download.kiwix.org/` (check each is reachable at implementation time; drop dead ones and ledger it).
- Mirror substitution replaces the prefix `https://download.kiwix.org/` only.
- Kiwix file names: `<name>_<YYYY-MM>.zim`; book key = `<name>`, date = `YYYY-MM`.
- `cargo fmt --all --check` and `cargo clippy --all-targets -- -D warnings` pass before every commit.
- No live deploy without the user's word.

## Review Focus

1. OPDS entry with no `length` or no acquisition link → entry shown without size and not selectable; page does not fail. (Task 2 test `entry_without_size_is_not_downloadable`.)
2. Catalog fetch fails and no cache → API returns an empty list with an `error` text, HTTP 200. (Task 3 test `no_network_no_cache_gives_error_text`.)
3. Same file selected twice or already in library → queued once / not queued. (Task 4 test `existing_and_duplicate_files_are_skipped`.)
4. Core restarts during a download → "index after download" still applies when the task completes. (Task 4 test `index_flag_survives_restart`.)
5. HTML folder listing with relative, absolute and `../` links → only `*.zim` inside the folder, names validated. (Task 2 test `dir_listing_keeps_only_zim_in_folder`.)

---

### Task 1: Fetch client in `rustmad-component`

**Files:**
- Create: `crates/rustmad-component/src/fetch.rs` (moved from `crates/rustmad-maps/src/fetch.rs`)
- Modify: `crates/rustmad-component/src/lib.rs`, `crates/rustmad-maps/src/*.rs` (imports), `crates/rustmad-maps/src/fetch.rs` (delete or re-export)
- Test: `crates/rustmad-component/tests/fetch_client.rs`; existing maps tests

**Interfaces:**
- Produces:
  - `pub fn requests_topic(requester: &str) -> String` → `"rustmad/fetch/requests/<requester>"`
  - `pub fn tasks_filter(requester: &str) -> String` → `"rustmad/fetch/tasks/<requester>/+"`
  - `pub const PROGRESS: &str = "rustmad/fetch/events/progress"`, `pub const STATUS: &str = "rustmad/components/fetch/status"`
  - `pub trait Outbox` (unchanged), `FetchClient::new(requester: &str, out: Arc<dyn Outbox>) -> Arc<FetchClient>`, other methods unchanged (`on_task`, `on_progress`, `set_online`, `state`, `progress`, `send`, `changes`, `request`), `FetchClient::offline(requester: &str)`.
  - `pub fn connect(requester: &str, p: Arc<Presence>) -> Result<Arc<FetchClient>, String>`
  - `on_progress` keeps only events whose `data.requester` equals the client's requester.

- [ ] **Step 1:** Write `fetch_client.rs`: `topics_follow_the_requester` (`requests_topic("core") == "rustmad/fetch/requests/core"`, `tasks_filter("core") == "rustmad/fetch/tasks/core/+"`); `progress_of_other_requesters_is_ignored` (client for `core` gets a progress event with `requester: "maps"` → `progress(ref) == None`).
- [ ] **Step 2:** Run `cargo test -p rustmad-component --test fetch_client`. Expected: FAIL (module missing).
- [ ] **Step 3:** Move the code; parametrize the requester; maps calls `connect("maps", p)`.
- [ ] **Step 4:** Run `cargo test -p rustmad-component -p rustmad-maps`. Expected: all pass (maps 262 tests still green).
- [ ] **Step 5:** Commit `refactor(fetch): fetch client in rustmad-component, any requester`.

### Task 2: Catalog parsing (`zim_catalog.rs`)

**Files:**
- Create: `crates/rustmad-core/src/zim_catalog.rs`, fixtures `crates/rustmad-core/tests/fixtures/kiwix_catalog_download.xml` (3 entries: one full, one without `length`, one Russian `nopic`), `crates/rustmad-core/tests/fixtures/zim_dir_listing.html`
- Modify: `crates/rustmad-core/src/lib.rs`
- Test: `crates/rustmad-core/tests/zim_catalog.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct CatalogEntry { pub name: String, pub title: String, pub language: String,
      pub category: String, pub flavour: String, pub date: String /* YYYY-MM */,
      pub size: Option<u64>, pub url: Option<String>, pub file: String }
  pub fn parse_opds(xml: &str) -> Result<Vec<CatalogEntry>, String>;
  pub fn parse_dir_listing(html: &str, base: &str) -> Vec<CatalogEntry>;
  pub fn mirror_url(url: &str, mirror: &str) -> String;
  pub fn valid_zim_file(name: &str) -> bool;
  pub fn book_key(file: &str) -> Option<(String, String)>; // (name, YYYY-MM)
  ```
  `url` points at the `.zim` (strip a trailing `.meta4` from the acquisition link). `file` = last path segment of `url`.

- [ ] **Step 1:** Tests: `opds_entry_has_size_url_and_file`; `entry_without_size_is_not_downloadable` (`size == None`, entry still listed); `meta4_link_becomes_zim_url`; `mirror_replaces_download_prefix_only` (`mirror_url("https://download.kiwix.org/zim/x.zim", "https://ftp.fau.de/kiwix/") == "https://ftp.fau.de/kiwix/zim/x.zim"`, other hosts unchanged); `dir_listing_keeps_only_zim_in_folder` (relative `a.zim` kept, `../b.zim` and `https://other/c.zim` dropped, `x.txt` dropped); `zim_names_are_validated` (`"a/b.zim"`, `"..zim"`, `"a b.zim"` false; `"wikipedia_ru_all_nopic_2026-11.zim"` true); `book_key_splits_name_and_date`.
- [ ] **Step 2:** Run `cargo test -p rustmad-core --test zim_catalog`. Expected: FAIL (module missing).
- [ ] **Step 3:** Implement. Reuse the XML reading style of `library::parse_catalog`.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(zim): catalog parsing — OPDS, folder listing, mirrors`.

### Task 3: Sources, collections, cache, marks (`zim_sources.rs`)

**Files:**
- Create: `crates/rustmad-core/src/zim_sources.rs`, `deploy/zim/collections.toml`
- Test: `crates/rustmad-core/tests/zim_sources.rs`

**Interfaces:**
- Consumes: Task 2 types.
- Produces:
  ```rust
  pub enum SourceKind { Kiwix, Opds, Dir, Collections }
  pub struct Source { pub id: String, pub name: String, pub kind: SourceKind, pub url: String, pub builtin: bool }
  pub struct Sources { /* state dir */ }
  impl Sources {
      pub fn new(state_dir: PathBuf, collections_file: PathBuf) -> Self;
      pub fn list(&self) -> Vec<Source>;              // builtin Kiwix + Collections + custom
      pub fn add(&self, name: &str, kind: SourceKind, url: &str) -> Result<Source, String>;
      pub fn remove(&self, id: &str) -> Result<(), String>; // builtin → Err
      pub async fn catalog(&self, id: &str, refresh: bool, now: u64) -> CatalogView;
  }
  pub struct CatalogView { pub entries: Vec<CatalogEntry>, pub groups: Vec<Group>,
      pub fetched_at: Option<u64>, pub error: Option<String> }
  pub struct Group { pub title: String, pub files: Vec<String>, pub missing: Vec<String> }
  pub enum Mark { Have, Newer, None }
  pub fn mark(entry: &CatalogEntry, library_files: &[String]) -> Mark;
  pub const MIRRORS: &[&str];
  ```
  Custom sources: `<state_dir>/zim-sources.json`. Cache: `<state_dir>/zim-catalog/<source id>.json`. HTTP client: timeout 60 s. `Collections` resolves each `name`+`flavour` of `collections.toml` against the cached Kiwix catalog, newest date wins; not found → `missing`.
  `collections.toml` format: `[[collection]] id, title_en, title_ru, books = [{ name, flavour }]`.

- [ ] **Step 1:** Tests (local axum or a fake server on 127.0.0.1 for the HTTP part): `custom_source_needs_http_url` (`ftp://` → Err); `builtin_source_cannot_be_removed`; `cache_is_used_within_24h` (second call does not hit the server); `refresh_skips_the_cache`; `no_network_no_cache_gives_error_text` (`entries` empty, `error` Some); `stale_cache_is_shown_when_network_fails`; `collection_takes_newest_date_and_lists_missing`; `mark_have_and_newer` (`have`: same file; `newer`: library has `x_2026-01.zim`, entry `x_2026-11.zim`).
- [ ] **Step 2:** Run `cargo test -p rustmad-core --test zim_sources`. Expected: FAIL.
- [ ] **Step 3:** Implement; write the four starter collections from the live Kiwix catalog (`Medicine`, `Survival and household`, `Tools and repair`, `Wikipedia RU (no pictures)`).
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(zim): sources, collections, catalog cache`.

### Task 4: Downloads (`zim_download.rs`) and the core fetch bus

**Files:**
- Create: `crates/rustmad-core/src/zim_download.rs`
- Modify: `crates/rustmad-core/src/components/bus.rs` (subscribe `tasks_filter("core")`, `PROGRESS`, `STATUS`; feed a `FetchClient`; an `Outbox` over the core `AsyncClient`), `crates/rustmad-core/src/http.rs` (`AppState::with_fetch`), `crates/rustmad-core/src/config.rs` (`[zim] library_share = "library"`, the dest prefix; default `"library"`)
- Test: `crates/rustmad-core/tests/zim_download.rs`

**Interfaces:**
- Consumes: Task 1 `FetchClient`, Task 2 `CatalogEntry`, `files::Files::{list, set_force_index}`.
- Produces:
  ```rust
  pub struct Pick { pub url: String, pub file: String, pub size: u64, pub title: String }
  pub enum PlanError { NoSpace { short: u64 }, BadFile(String), FetchOffline }
  pub fn plan(picks: &[Pick], have: &[String], free: u64) -> Result<Vec<Pick>, PlanError>;
  pub struct Downloads { /* state dir, fetch client */ }
  impl Downloads {
      pub fn start(&self, picks: Vec<Pick>, index_after: bool) -> Result<Vec<String /* ref */>, PlanError>;
      pub fn cancel(&self, r#ref: &str) -> Result<(), String>;
      pub fn queue(&self) -> Vec<QueueItem>; // ref, title, state, done, total
      pub fn on_done(&self, r#ref: &str, files: &Files); // set_force_index if flagged
  }
  ```
  `ref` = file name without `.zim`. Request body: `{"op":"download","ref":..,"url":..,"dest":"library/<file>","label":<title>}` (same fields as maps' requests; check `rustmad-fetch/src/task.rs`). Index flags: `<state_dir>/zim-downloads.json` (`ref → index_after`). Free space: `fs4::available_space(library_dir)`.

- [ ] **Step 1:** Tests: `plan_refuses_when_space_is_short` (free = sizes + 1 GiB − 1 → `NoSpace{short:1}`); `plan_accepts_with_margin`; `existing_and_duplicate_files_are_skipped`; `bad_file_name_is_refused`; `start_sends_one_request_per_file` (fake `Outbox` records topic `rustmad/fetch/requests/core` and `dest == "library/<file>"`); `offline_fetch_refuses_start`; `index_flag_survives_restart` (new `Downloads` on the same state dir, `on_done` calls `set_force_index`); `cancel_sends_cancel_op`.
- [ ] **Step 2:** Run `cargo test -p rustmad-core --test zim_download`. Expected: FAIL.
- [ ] **Step 3:** Implement; on a task state `done` from the bus call `on_done`.
- [ ] **Step 4:** Run `cargo test -p rustmad-core`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(zim): downloads through fetch, index after download`.

### Task 5: HTTP API

**Files:**
- Modify: `crates/rustmad-core/src/http.rs`, `crates/rustmad-core/src/ops.rs` (or a new `ops_zim.rs` beside it)
- Test: `crates/rustmad-core/tests/zim_http.rs`

**Interfaces:**
- Consumes: Tasks 3–4.
- Produces (JSON, core auth as for `/ops/*`):
  - `GET /ops/zim/sources` → `{sources:[Source], mirrors:[str], fetch_online: bool, auto_index: bool, free: u64}`
  - `POST /ops/zim/sources` `{name, kind:"opds"|"dir", url}` → `Source`; `DELETE /ops/zim/sources/{id}`
  - `GET /ops/zim/catalog?source=<id>&refresh=0|1` → `CatalogView` with `mark` per entry
  - `POST /ops/zim/download` `{mirror, index_after, picks:[{url,file,size,title}]}` → `{refs:[..]}`; `NoSpace` → 409 `{error, short}`; `FetchOffline` → 503
  - `GET /ops/zim/queue` → `[QueueItem]`; `POST /ops/zim/cancel` `{ref}`
  - The server applies `mirror_url` to each pick; it does not trust a mirror outside `MIRRORS` for the Kiwix source.

- [ ] **Step 1:** Tests: `catalog_needs_auth` (401 without token); `download_without_space_is_409`; `download_rewrites_to_chosen_mirror`; `unknown_mirror_is_refused` (400); `fetch_offline_is_503`; `custom_source_roundtrip` (POST, GET lists it, DELETE).
- [ ] **Step 2:** Run `cargo test -p rustmad-core --test zim_http`. Expected: FAIL.
- [ ] **Step 3:** Implement the routes.
- [ ] **Step 4:** Run `cargo test -p rustmad-core`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(zim): /ops/zim API`.

### Task 6: Panel in the Library tab

**Files:**
- Modify: `crates/rustmad-core/src/ui.rs` (library section ~line 393), `crates/rustmad-core/static/ops.js`, core CSS used by ops pages, `crates/rustmad-core/locales/en.toml`, `crates/rustmad-core/locales/ru.toml`
- Test: `crates/rustmad-core/tests/` (the existing UI page test file) + `node --check static/ops.js`

**Interfaces:**
- Consumes: Task 5 API.
- Produces: ids `zim-add` (button), `zim-panel`, `zim-source`, `zim-mirror`, `zim-filter`, `zim-lang`, `zim-category`, `zim-flavour`, `zim-list`, `zim-summary`, `zim-index`, `zim-download`, `zim-queue`, `zim-add-source`.

Behaviour: the panel is hidden until `zim-add` is pressed; `×` hides it; the list scrolls inside the panel; the summary bar (`zim-summary` + `zim-index` + `zim-download`) sticks to the panel bottom; `zim-index` starts as `auto_index`; `zim-download` is disabled with a reason when `fetch_online` is false or nothing is selected; mark `have` → row disabled with «уже есть»; `newer` → «есть новее»; no size → row disabled; collection groups have a «select all» box; `zim-queue` refreshes every 5 s and stays visible with the panel closed; a 409 shows the shortfall in GB; the catalog error text is shown above the list with the cache date.

- [ ] **Step 1:** Test `library_tab_has_the_zim_panel` (page contains every id above and the en/ru keys exist in both locale files).
- [ ] **Step 2:** Run it. Expected: FAIL.
- [ ] **Step 3:** Implement HTML, JS, CSS, texts.
- [ ] **Step 4:** Run `cargo test -p rustmad-core` and `node --check crates/rustmad-core/static/ops.js`. Expected: pass.
- [ ] **Step 5:** Commit `feat(zim): add-books panel in the Library tab`.

### Task 7: Installer — shared library folder and the `core` requester

**Files:**
- Modify: `installer/install.sh` (`install_fetch`: `requesters = ["maps", "core"]`; after provisioning, `share_rw "$_cv" "$ENV_NAME" core /var/db/rustmad/library` when the core env exists; core install: same share when fetch exists — mirror the maps pattern at lines 535 and 660–670), `crates/rustmad-install/src/components.rs` (requesters include `core`), `crates/rustmad-install/src/compose.rs` (core library volume also mounted in fetch at `<fetch root>/core/library`), local mode: core `library_dir` and fetch `<root>/core/library` point to the same folder (symlink not allowed by `store::target`; use the fetch root layout as the core library path or document the choice as a ruling)
- Test: `installer/tests/test-templates.sh` (new checks), `crates/rustmad-install/tests/*`

- [ ] **Step 1:** Tests: installer check `fetch_requesters_include_core`; `core_library_shared_with_fetch` (fake mount log has `.../var/db/rustmad/library .../var/db/rustmad-fetch/data/core/library nullfs rw`); Rust tests `compose_shares_core_library_with_fetch`, `fetch_toml_requesters_include_core`, local mode path equality.
- [ ] **Step 2:** Run `sh installer/tests/test-templates.sh` and `cargo test -p rustmad-install`. Expected: new checks FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run both. Expected: pass; `cargo test --workspace` green.
- [ ] **Step 5:** Commit `feat(install): core library shared with the download queue`.

## After the plan

- Whole-branch review, then push `zim-catalog` and a PR only on the user's word.
- Live deploy (Sylve jails) only on the user's word: core binary, fetch.toml requesters, `share_rw` core library, restart core and fetch.
