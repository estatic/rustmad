# Maps + LLM route review and one LLM switch — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A "Review with AI" button on the maps route panel: an LLM agent reviews the built land route against the chosen settings, proposes points/settings, core verifies and compares, the user accepts; plus one Operations setting that switches the chat LLM for core and every ZeroClaw agent.

**Architecture:** Maps gets a per-stretch route analysis (`Router::analyze`) behind `POST /api/route/report` and MCP `route_report`. A new ZeroClaw agent `reviewer` (read-only maps tools) answers with one JSON proposal; core endpoint `POST /maps/review` asks it, validates, re-measures old and new routes itself through the MCP gateway and judges "better". Core gets `[llm]` named providers with a live handle shared by translator, curator and web summarizer; `llm.active` in Operations switches them and patches ZeroClaw agents.

**Tech Stack:** Rust (axum, tokio, serde, toml_edit, reqwest, wiremock in tests), ZeroClaw 0.9.0 (agents, risk profiles, `PATCH /api/config`), vanilla JS + MapLibre in `crates/rustmad-maps/static/maps.js`.

**Spec:** `docs/superpowers/specs/2026-12-05-maps-ai-navigator-design.md`

## Global Constraints

- English code, docs and default UI; Russian in `docs/ru/` and locale files (`crates/rustmad-maps/locales/ru.toml`, core locales).
- Secrets never in argv or logs; the ZeroClaw token is read from the config as today.
- No home-network addresses, host names or internal notes in the tree (the pre-push hook blocks them): examples use `<pc>` / `localhost`.
- Numbers shown to the user never come from the model's text: core re-measures.
- A proposal changes nothing before "Accept"; the agent has no write tools.
- Limits: ≤ 25 points, `wish` ≤ 300 chars, stretches merged below 500 m, towns from 2 000 inhabitants, ≤ 200 stretches, MCP text ≤ 4 KB, agent ≤ 12 tool calls, review wall time 120 s, ≤ 4 candidates (skill).
- "Better" order: violations → people-km → chokepoints → time.
- Embeddings stay on `[provider] base_url`.
- Live changes on jails only with the user's word at deploy time; backups `.bak-pre-maps-ai`.

## Review Focus

1. The agent answers prose, two JSON blocks, or JSON with `[lat, lon]` swapped → core takes the last block, retries once, range-checks; a swapped pair far from the old route is `verdict: "invalid"`, never drawn as a proposal. (Task 3 tests `proposal_last_block_wins`, `swapped_coordinates_are_invalid`.)
2. The proposal is worse or equal by the user's settings → `verdict: "not_better"`, UI shows Discard as the default action. (Task 3 `worse_proposal_is_not_better`.)
3. Switching `llm.active` while a review or translation is in flight → the running call finishes on the old provider, the next one uses the new one; no panic, no mixed state. (Task 5 `switch_during_call_keeps_old_for_running_call`.)
4. ZeroClaw unreachable or refusing the patch → core still switches its own calls and reports the mismatch in services. (Task 6 `zeroclaw_patch_failure_reported`.)
5. A route with no violations and no towns → the agent's `points: null` gives `verdict: "unchanged"` and the UI says the route already fits. (Task 3 `null_points_is_unchanged`.)

---

### Task 0: Spike — can core switch ZeroClaw agents remotely?

**Files:**
- Create: `docs/maps-spike-zeroclaw-switch.md`

- [ ] **Step 1:** On a copy of the live ZeroClaw config (`--config-dir`, with `.secret_key`), run `zeroclaw config schema` and find the JSON Pointer of an agent's `model_provider` (expected `/agents/<alias>/model_provider`).
- [ ] **Step 2:** Against the live gateway from the core jail, with the paired token core already uses (`zeroclaw_token`): `GET /api/config/status`, then `PATCH /api/config` with `[{"op":"test",...},{"op":"replace","path":"<pointer of agents/operator/model_provider>","value":"llamacpp.pc"}]` (same value as now: a no-op patch), then `GET /api/config/reload-status`. Record status codes, whether the endpoint is loopback/admin-only, and whether a real change takes effect without a restart (switch `operator` to `ollama.home` and back, ask one question each time).
- [ ] **Step 3:** Write the findings and the decision in `docs/maps-spike-zeroclaw-switch.md`: **A** = core patches over HTTP; **B** = helper `rustmad-zc-switch` in the ZeroClaw jail (spec §7). Task 6 follows this decision.
- [ ] **Step 4:** Commit `docs(maps): spike — switching ZeroClaw providers remotely`.

Expected: a clear A or B with evidence. Live config restored to `llamacpp.pc` for all agents.

---

### Task 1: Route analysis in maps (`Router::analyze`, report API, MCP `route_report`)

**Files:**
- Modify: `crates/rustmad-maps/src/route.rs` (new types, `Router::analyze`, `people_km` helper)
- Modify: `crates/rustmad-maps/src/lib.rs` (`AppState::analyze`), `src/http.rs` (`api_report` adds `analysis`), `src/mcp.rs` (tool `route_report`)
- Modify: `crates/rustmad-maps/examples/route_dbg.rs` (use `analyze` for people-km)
- Test: `crates/rustmad-maps/tests/route.rs`, `tests/route_api.rs`, `tests/mcp.rs`

**Interfaces:**
- Produces (in `route.rs`, all `Serialize`):
  - `pub struct Analysis { pub totals: Totals, pub towns: Vec<TownHit>, pub stretches: Vec<Stretch>, pub chokepoints: Vec<Chokepoint> }`
  - `pub struct Totals { pub time_min: f64, pub length_km: f64, pub people_km: f64, pub km_by_class: BTreeMap<String, f64>, pub chokepoints: BTreeMap<String, u32>, pub violations: u32 }`
  - `pub struct TownHit { pub name: String, pub population: u64, pub km_inside: f64, pub entry: [f64; 2] }`
  - `pub struct Stretch { pub from_km: f64, pub to_km: f64, pub class: String, pub people_km: f64, pub start: [f64; 2], pub end: [f64; 2], pub violates: Vec<String> }`
  - `pub fn Router::analyze(&self, points: &[[f64; 2]], s: &Settings) -> Result<Analysis, RouteError>`
  - Class names: `motorway, trunk, primary, secondary, tertiary, minor, service, track, ferry` (from `CLASS_*`).
  - `violates` strings: `"<class> <level>"` for a stretch whose class setting is `strong` or `forbid` (e.g. `"motorway strong"`), and `"people strong"` / `"people forbid"` when the stretch's mean closeness ≥ 0.5 and `people` is `strong`/`forbid`. `Totals.violations` = number of stretches with a non-empty `violates`.
  - people-km of an arc = `arc_len_m × people[arc] / 255 / 1000` (the router's own closeness).
  - Towns: places with `effective_population ≥ 2000` whose inner half-zone (`zone_radius_m / 2`) the route geometry enters; `km_inside` summed over the route; `entry` = first point inside.
  - Stretches: consecutive arcs with the same class; a stretch shorter than 500 m merges into its longer neighbour; then while more than 200, merge the shortest into its neighbour.
- HTTP: `POST /api/route/report` answer gains `"analysis": Analysis` (existing `route`, `chokepoints` unchanged).
- MCP `route_report`: arguments as `route` (`points`, `settings`) plus hidden boolean `json`. Text answer (default) ≤ 4 KB: totals line, towns line, then stretches with non-empty `violates` (`km 12.0–19.5 primary, people-km 3.1: people strong`), truncated with `… N more`. `json: true` → the `Analysis` JSON as text (used by core).

- [ ] **Step 1: Write failing tests in `tests/route.rs`**

```rust
#[test]
fn analyze_counts_people_km_and_town_through_centre() {
    // mod people: town(pop "2000") fixture, settings people = Strong, other Allow
    let a = town("2000").analyze(&[[15.0, 45.0], [15.03, 45.0]], &strong_people()).unwrap();
    assert!(a.totals.people_km > 0.0);
    assert_eq!(a.towns.len(), 1);
    assert!(a.towns[0].km_inside > 0.0);
    assert!(a.stretches.iter().any(|s| s.violates.contains(&"people strong".to_string())));
    assert_eq!(a.totals.violations as usize, a.stretches.iter().filter(|s| !s.violates.is_empty()).count());
}

#[test]
fn analyze_flags_strong_class_and_totals_match_route() {
    let s = Settings { motorway: Level::Strong, ..Settings::default() };
    let r = router();
    let a = r.analyze(&[[15.0, 45.0], [15.03, 45.0]], &s).unwrap();
    let rt = r.route(&[[15.0, 45.0], [15.03, 45.0]], &s).unwrap();
    assert!((a.totals.length_km - rt.length_m as f64 / 1000.0).abs() < 0.01);
    assert!((a.totals.time_min - rt.time_s as f64 / 60.0).abs() < 0.1);
    let km: f64 = a.km_by_class_sum();   // helper in the test: sum of totals.km_by_class
    assert!((km - a.totals.length_km).abs() < 0.01);
}

#[test]
fn analyze_merges_short_stretches() {
    let a = router().analyze(&[[15.0, 45.0], [15.03, 45.0]], &Settings::default()).unwrap();
    assert!(a.stretches.iter().all(|s| s.to_km - s.from_km >= 0.5) || a.stretches.len() == 1);
    assert_eq!(a.stretches.first().unwrap().from_km, 0.0);
    assert!((a.stretches.last().unwrap().to_km - a.totals.length_km).abs() < 0.01);
}
```

(`strong_people()` = `Settings { people: Level::Strong, ..Settings::default() }`; `km_by_class_sum` is a local fn over `totals.km_by_class.values()`.)

- [ ] **Step 2:** Run `cargo test -p rustmad-maps --test route analyze` → FAIL (no method `analyze`).
- [ ] **Step 3:** Implement the types and `Router::analyze` in `route.rs` (reuse `prepare`, `metric`, `query`, and the chokepoint code of `report` — extract it into `fn chokepoints(&self, arcs: &[usize], s: &Settings) -> Vec<Chokepoint>` used by both).
- [ ] **Step 4:** Run the route tests → PASS.
- [ ] **Step 5: Failing API/MCP tests.** In `tests/route_api.rs`: `report_has_analysis` — `POST /api/route/report` answer has `analysis.totals.length_km > 0` and `analysis.stretches` non-empty. In `tests/mcp.rs`: `route_report_text_and_json` — `tools/list` has `route_report`; text answer contains `people-km` and is ≤ 4096 bytes; with `"json": true` the text parses as JSON with `totals`.
- [ ] **Step 6:** Implement `AppState::analyze(req: RouteRequest) -> Result<route::Analysis, route::RouteError>` (same permit/spawn_blocking pattern as `report`), the `analysis` field, the MCP tool (read-only, listed in the manifest like `route`); switch `route_dbg` to `analyze` for people-km.
- [ ] **Step 7:** `cargo test -p rustmad-maps && cargo clippy -p rustmad-maps --all-targets -- -D warnings` → all pass, no warnings.
- [ ] **Step 8:** Commit `feat(maps): route analysis — stretches, people-km, towns, violations; MCP route_report`.

---

### Task 2: Agent `reviewer` (ZeroClaw template and skill)

Ruling in the plan: the existing chat agent `navigator` (part 3c) hides `maps_route` on purpose for small models; the review gets its own agent `reviewer` with its own risk profile, so neither job weakens the other. The spec's "navigator" for the review means this agent.

**Files:**
- Modify: `agent/zeroclaw.toml` (agent `reviewer`, risk profile, skill bundle `review`), `agent/README.md`
- Create: `agent/skills/reviewer.md`
- Test: `crates/rustmad-core/tests/agent_template.rs` (new)

**Interfaces:**
- Produces: agent alias `reviewer`; tools `rustmad__maps_route_report`, `rustmad__maps_find_place`, `rustmad__maps_blockages` (allowed = auto_approve = exactly these); `excluded_tools` includes `rustmad__maps_route`, `rustmad__maps_block_add`, `rustmad__maps_block_remove`, `rustmad__library_ingest`; `mcp_bundles = ["library"]` (the `/mcp` server), `skill_bundles = ["review"]`; risk profile sets the tool-call budget to 12 if ZeroClaw supports it (key from `zeroclaw config schema`; else note in README).
- The answer contract (skill): exactly one fenced `json` block, last in the answer: `{"points": [[lon,lat],...] | null, "settings": {<key>: <level>} | null, "why": [string, ...]}`; `why` ≤ 5 lines; coordinates `[lon, lat]`.

- [ ] **Step 1: Failing test `reviewer_agent_is_read_only`** in `tests/agent_template.rs`: parse `../../agent/zeroclaw.toml` with `toml`; assert `agents.reviewer.risk_profile == "reviewer"`; the set of `risk_profiles.reviewer.allowed_tools` equals the three tools above; `auto_approve` equals `allowed_tools`; no allowed tool contains `block_add`, `block_remove`, `ingest`, `ops_`; `excluded_tools` contains `rustmad__maps_route`. Second test `reviewer_skill_states_the_json_contract`: `agent/skills/reviewer.md` contains `"points"`, `"settings"`, `"why"`, `[lon, lat]`, `maps_route_report`.
- [ ] **Step 2:** Run → FAIL (no `reviewer`).
- [ ] **Step 3:** Add the agent and write `reviewer.md`: role; input form (core sends route points, settings in words, wish, and the report text); method — read violations and towns; try ≤ 4 candidates (a via-point 2–10 km beside a violating stretch away from the town/major road, a different ferry/bridge, one setting one level stricter); call `maps_route_report` for each; keep the best by violations → people-km → chokepoints → time; if none is better, `points: null` with the reason; answer contract; "use only numbers from tool answers". README: install steps for the `review` bundle (as `nav`).
- [ ] **Step 4:** Run → PASS. Commit `feat(agent): reviewer agent — read-only route review with a JSON proposal`.

---

### Task 3: Core `POST /maps/review`

**Files:**
- Create: `crates/rustmad-core/src/review.rs` (prompt, proposal parsing, comparison)
- Modify: `src/config.rs` (`zeroclaw_review_agent`, default `"reviewer"`, env `RUSTMAD_ZEROCLAW_REVIEW_AGENT`), `src/http.rs` (`with_review_chat`, route `POST /maps/review`, auth as `/c/maps/api/*`), `src/main.rs` (build the client), `src/lib.rs` (`pub mod review`)
- Test: `crates/rustmad-core/tests/review.rs` (unit + HTTP with `FakeZeroclaw` from `tests/common` as in `nav_chat.rs`, and a wiremock maps component as in `library_along.rs`)

**Interfaces:**
- Consumes: maps MCP `route_report` with `json: true` (Task 1) through `gateway(state).call("maps_route_report", args)`; agent `reviewer` (Task 2).
- Produces:
  - `pub struct Proposal { pub points: Option<Vec<[f64; 2]>>, pub settings: Option<serde_json::Map<String, Value>>, pub why: Vec<String> }`
  - `pub fn parse_proposal(answer: &str) -> Result<Proposal, String>` — last fenced ```json block (or last top-level `{…}`), ≤ 25 points, lon ∈ [-180,180], lat ∈ [-90,90], settings keys ∈ {motorway, trunk, primary, ferry, tunnel, bridge, track, people}, levels ∈ {allow, little, strong, forbid}, `why` ≤ 5 strings ≤ 300 chars each.
  - `pub enum Verdict { Better, NotBetter, Unchanged, Invalid }` (serde lowercase / snake_case: `better`, `not_better`, `unchanged`, `invalid`)
  - `pub fn compare(old: &Value, new: &Value) -> Verdict` over `totals`: violations, then `people_km` (better if ≥ 1 % lower), then chokepoint count, then `time_min`; first differing criterion decides; all equal → `NotBetter`.
  - Request `{points: [[lon,lat]...], settings: {...}, wish?: string}`; answer `{verdict, old: Analysis, new: Analysis|null, proposal: {points, settings}|null, why: [..], model}`.
  - Errors: no review agent configured → 503 `"route review (zeroclaw) is not configured"`; agent unavailable → 502 (chat error text); no valid JSON after one retry → 502 `"the reviewer gave no proposal"`; maps unavailable → 502 `"maps component unavailable"`; bad input → 400.
  - Prompt: `[reply language: <ui lang>]`, the points, the settings as `key: level` lines, the wish (quoted, marked as user text), and the old route's MCP text report; retry message: `Answer only the JSON block.` in the same session.
  - Invalid: proposal points whose first/last point is > 2 km from the old first/last point → `Invalid` (catches swapped `[lat, lon]`); routing error on the proposal → `Invalid`.
  - Overall timeout 120 s → 504 `"route review timed out"`.

- [ ] **Step 1: Failing unit tests** in `tests/review.rs`: `proposal_last_block_wins` (two json blocks → second), `proposal_rejects_bad_level_and_too_many_points`, `swapped_coordinates_are_invalid` (via HTTP test below), `compare_orders_by_violations_then_people_km` (old `{violations:2, people_km:10}` vs new `{violations:1, people_km:30}` → Better; equal violations, people_km 10 → 9.95 → NotBetter (< 1 %); 10 → 8 → Better), `worse_proposal_is_not_better`.
- [ ] **Step 2:** Run → FAIL. **Step 3:** implement `review.rs` parse/compare. **Step 4:** run → PASS.
- [ ] **Step 5: Failing HTTP tests:** `review_better_proposal` (fake agent answers a valid block; wiremock maps returns old analysis with violations 2 and new with 0 → 200, `verdict: "better"`, `new.totals` equals the wiremock's numbers, not numbers written in the agent's text); `null_points_is_unchanged`; `retry_once_then_502` (agent answers prose twice → 502, exactly two agent messages); `no_review_agent_is_503`; `review_needs_ops_access` (no token on a non-open-ops core → 401).
- [ ] **Step 6:** Implement the handler and wiring. **Step 7:** `cargo test -p rustmad-core && cargo clippy -p rustmad-core --all-targets -- -D warnings` → pass.
- [ ] **Step 8:** Commit `feat(core): POST /maps/review — the reviewer proposes, core re-measures and judges`.

---

### Task 4: Maps UI — "Review with AI"

**Files:**
- Modify: `crates/rustmad-maps/static/maps.js`, `static/maps.css`, the route panel HTML (where `#maps-route-settings` is rendered), `locales/en.toml`, `locales/ru.toml`
- Test: `crates/rustmad-maps/tests/ui.rs`

**Interfaces:**
- Consumes: `POST /maps/review` (Task 3) — same origin, the page is served under core.
- Produces UI ids: `#maps-review` (button), `#maps-review-wish` (input, maxlength 300), `#maps-review-status`, `#maps-review-result` (table + why + `#maps-review-accept`, `#maps-review-discard`); map source/layer `review-route` (dashed old route kept as `route`).
- Locale keys: `review_button`, `review_wish_placeholder`, `review_wait`, `review_cancel`, `review_better`, `review_not_better`, `review_unchanged`, `review_invalid`, `review_accept`, `review_discard`, `review_col_old`, `review_col_new`, `review_time`, `review_length`, `review_people_km`, `review_violations`, `review_chokepoints`, `review_towns`.

- [ ] **Step 1: Failing test `route_panel_has_review_controls`** in `tests/ui.rs`: the page HTML (en and ru) contains `id="maps-review"`, `id="maps-review-wish"`, `maxlength="300"`, and the en/ru texts of `review_button`.
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement: button enabled only when `built`; click → POST `{points: coords(), settings: settings(), wish}` with an `AbortController` (Cancel); on answer draw `new.geometry`-less proposal by calling the existing route build for `proposal.points` into layer `review-route`; table old/new from `old.totals`/`new.totals`; verdict text; Accept (default focus only for `better`) → replace `points` (and settings selects) and rebuild; Discard → remove layer and result. Errors → status line with the server's `error`.
- [ ] **Step 4:** Run `cargo test -p rustmad-maps --test ui` → PASS.
- [ ] **Step 5:** Manual check with Playwright on the navtest stack (local core + maps + fake or live reviewer): build Split → Hvar-like land route, press Review, see table, Discard, Accept. Record in the commit message.
- [ ] **Step 6:** Commit `feat(maps-ui): Review with AI — proposal beside the route, accept or discard`.

---

### Task 5: Named LLM providers with a live switch in core

**Files:**
- Create: `crates/rustmad-core/src/llm.rs`
- Modify: `src/config.rs` (`[llm]`), `src/translate.rs`, `src/curate.rs`, `src/web/summary.rs`, `src/web/mod.rs`, `src/main.rs`, `src/services.rs`, `rustmad.example.toml`, `docs/install.md`, `docs/ru/install.md` if present
- Test: `crates/rustmad-core/tests/config.rs`, `tests/llm.rs` (new)

**Interfaces:**
- Config:
  - `pub struct LlmCfg { pub active: String, pub providers: BTreeMap<String, LlmProvider> }`, `pub struct LlmProvider { pub base_url: String, pub model: String, #[serde(default)] pub api_key: Option<String>, #[serde(default)] pub zeroclaw_provider: Option<String> }`; `Config.llm: Option<LlmCfg>`.
  - Load error when `active` is not a key of `providers`: `ConfigError::Parse`-like message `llm.active "<x>" is not in [llm.providers]`.
  - `pub fn Config::chat_provider(&self) -> ProviderCfg` — with `[llm]`: the active entry (its own `api_key`, never `provider.api_key`); without: `provider.chat()` (today's behaviour).
- Live handle (`llm.rs`): `pub struct Llm { inner: RwLock<Arc<ProviderCfg>>, active: RwLock<String> }`, `pub fn Llm::new(name: &str, p: ProviderCfg) -> Arc<Llm>`, `pub fn current(&self) -> Arc<ProviderCfg>`, `pub fn active(&self) -> String`, `pub fn set(&self, name: &str, p: ProviderCfg)`. A call takes `current()` once at its start (snapshot), so a switch mid-call does not mix providers.
- `Translator::new(llm: Arc<Llm>, dir)`, `Curator::new(llm: Arc<Llm>, wiki, manifest)`, `Summarizer::new(llm: Arc<Llm>)`, `Web::new(cfg, llm: Arc<Llm>, net)`: each reads `llm.current()` per call instead of stored `llm_url/model/api_key`.
- `AppState::with_llm(Arc<Llm>)`, `AppState::llm()`.
- Services: target `llm` named `llm (<active>)` probing the active `base_url`.

- [ ] **Step 1: Failing tests:** `tests/config.rs` `llm_table_selects_active_provider_for_chat` (two entries, active `llamacpp` → `chat_provider().base_url` is its URL, `api_key` is the entry's, embeddings `provider.base_url` unchanged), `llm_active_must_exist`, `without_llm_table_chat_provider_is_provider_chat`; `tests/llm.rs` `switch_during_call_keeps_old_for_running_call` (take `current()`, `set` another, the taken snapshot keeps the old URL, a new `current()` gives the new one), `translator_uses_switched_provider` (two wiremock LLMs; translate once, `set`, translate again → each server got exactly one request).
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement. **Step 4:** Update test helpers that construct `Translator`/`Curator`/`Web` (pass `Llm::new("test", cfg)`). **Step 5:** `cargo test -p rustmad-core && cargo clippy ...` → pass.
- [ ] **Step 6:** Docs: `[llm]` example in `rustmad.example.toml` (commented, `<pc>` hosts) and a paragraph in `docs/install.md`.
- [ ] **Step 7:** Commit `feat(core): named LLM providers with a live switch for chat calls`.

---

### Task 6: Operations setting `llm.active` and the ZeroClaw switch

**Files:**
- Modify: `crates/rustmad-core/src/ops.rs` (`Kind::LlmName`, apply live), `src/llm.rs` (`ZeroclawSwitch`), `src/config.rs` (`zeroclaw_agents: Vec<String>`, default `["assistant","operator","navigator","reviewer"]`), `src/services.rs` (mismatch line), `agent/skills/ops.md` (key `llm.active`), and — if Task 0 chose B — `deploy/zeroclaw/rustmad-zc-switch` (sh, allow-list) + `agent/README.md`
- Test: `crates/rustmad-core/tests/ops.rs`, `tests/llm.rs`

**Interfaces:**
- Consumes: `Llm` (Task 5); Task 0 decision.
- Produces:
  - `set_setting(state, "llm.active", name)`: validates `name` ∈ configured providers (else 400 listing them); writes `[llm] active` with `toml_edit`; calls `state.llm().set(name, entry)`; then the ZeroClaw switch; answer `{"key","value","restart_required": false, "zeroclaw": "switched" | "not switched: <reason>" | "no zeroclaw_provider for <name>"}`.
  - Decision A: `pub async fn switch_zeroclaw(url: &str, token: Option<&str>, agents: &[String], provider: &str) -> Result<(), String>` — `PATCH /api/config` (JSON Patch `replace` per agent pointer from Task 0), then poll `GET /api/config/reload-status` up to 10 s.
  - Decision B: core cannot run the helper; answer `"zeroclaw": "run rustmad-zc-switch <provider> in the ZeroClaw jail"` and the ops agent skill tells the operator to do it.
  - Services: when ZeroClaw reports (A: `GET /api/config` agents' `model_provider`) a provider different from the active entry's `zeroclaw_provider`, add target/status `zeroclaw-llm` `down` with detail `agents on <x>, core on <y>`.
  - The URL/keys of `[llm.providers]` are not settable over the network (only `llm.active`).

- [ ] **Step 1: Failing tests:** `tests/ops.rs` `llm_active_switches_live_without_restart` (config with two providers; `set_setting("llm.active","ollama")` → answer `restart_required: false`, `state.llm().active() == "ollama"`, file has `active = "ollama"`); `llm_active_rejects_unknown_name`; `llm_provider_urls_not_settable` (`llm.providers.x.base_url` → 400). `tests/llm.rs` (decision A) `zeroclaw_patch_sends_one_replace_per_agent` (wiremock: PATCH body has 4 `replace` ops with the provider value; reload-status ok → `"switched"`), `zeroclaw_patch_failure_reported` (PATCH 403 → core still switched, answer `"not switched: HTTP 403"`).
- [ ] **Step 2:** Run → FAIL. **Step 3:** Implement. **Step 4:** Run full core suite + clippy → pass.
- [ ] **Step 5:** Commit `feat(core): llm.active in Operations switches core and ZeroClaw agents`.

---

### Task 7: Local acceptance on real data, then deploy on the user's word

**Files:**
- Modify: `docs/superpowers/specs/2026-12-05-maps-ai-navigator-design.md` (§9 results), `README.md` roadmap line

- [ ] **Step 1:** Local stack: core (this branch) + maps with the navtest graph that covers Modlniczka → 45.0149, 14.8999 + live ZeroClaw is NOT touched: use a local ZeroClaw only if one exists; else run the review against the live `reviewer` agent after deploying it (Step 4) — record which.
- [ ] **Step 2:** Acceptance: (a) Modlniczka case with motorway/trunk/primary/ferry forbid + people strong → `verdict: "better"` with fewer people-km or violations; Accept rebuild shows the same totals as the `new` column. (b) A route that already fits → `unchanged`. (c) `llm.active` ollama ↔ llamacpp in Operations: the public chat, Operations chat and the review answer with the switched model (`model` field), no restarts. (d) The reviewer cannot call `maps_block_add` (ask it to; it refuses or the call is not available).
- [ ] **Step 3:** Write the results into spec §9; commit `docs: maps AI review — acceptance results`.
- [ ] **Step 4 (only on the user's word):** deploy — ZeroClaw: add `reviewer` agent + `review` skill bundle, `navigator` if missing; core: binary + `[llm]` in `rustmad.toml`, `zeroclaw_review_agent`; maps component per its deploy notes; backups `.bak-pre-maps-ai`; verify services and one review via https.

---

## Revision (spec §10): candidates by maps, the LLM chooses

### Task 8: maps `Router::alternatives` and MCP `route_alternatives`

**Files:** `crates/rustmad-maps/src/route.rs`, `src/lib.rs` (`AppState::alternatives`), `src/mcp.rs`; tests in `tests/route.rs` (mod analyze), `tests/route_api.rs`.

**Interfaces (produces):**
- `pub struct Candidate { pub label: String, pub points: Vec<[f64; 2]>, pub analysis: Analysis }` (Serialize).
- `pub fn Router::alternatives(&self, points: &[[f64; 2]], s: &Settings, judge: &Settings, max: usize) -> Result<Vec<Candidate>, RouteError>` — error only when the original route fails; empty when no violating stretch.
- Offsets `ALT_OFFSETS_KM = [5.0, 10.0]`, both sides, `ALT_STRETCHES = 2`, `ALT_MAX = 8`.
- MCP `route_alternatives`: args as `route_report` (+ hidden `json`, `judge_settings`); json → `{"candidates": [Candidate…]}`; text → one line per candidate.

- [ ] Tests (RED first): `alternatives_detour_around_town` (town fixture, people strong: at least one candidate with fewer people-km than the original, every candidate keeps the user's start and finish, has exactly one more point); `alternatives_empty_without_violations` (default settings → empty); API `route_alternatives_json` (tools/list has it read-only; json parses with `candidates` array).
- [ ] Implement; full maps suite + clippy; commit `feat(maps): route alternatives — detour candidates around violating stretches`.

### Task 9: core `/maps/review` on candidates

**Files:** `crates/rustmad-core/src/review.rs`; tests `tests/review.rs` (rewrite the HTTP part).

**Interfaces:**
- `pub fn parse_choice(answer: &str, n: usize) -> Result<(Option<usize>, Vec<String>), String>` — last JSON block `{"choice": 1..=n | null, "why": [...]}`.
- `pub fn rank_key(a: &Value) -> (u64, f64, f64, f64)` (violations, people_km, chokepoints, time_min).
- Flow per spec §10.2; prompt: settings lines, wish, then `Candidate k: <label>; <brief totals>` for the top 3; LLM failure → best candidate, why `["chosen by measurement; the AI did not answer"]`.

- [ ] Tests (RED first): `unchanged_without_violations_skips_llm` (FakeZeroclaw sees 0 connections); `no_better_candidate_skips_llm` (candidates worse → `no_better_found`, 0 connections); `llm_choice_picks_candidate` (two better candidates, agent answers choice 2 → proposal = candidate 2 points, verdict better, numbers from maps); `llm_failure_falls_back_to_best` (agent prose twice → 200, best candidate, fallback why); `choice_out_of_range_retries_then_falls_back`; keep `review_needs_ops_access`, `review_rejects_bad_input`, `no_review_agent_is_503` (503 only when candidates exist and no agent? → rule: no agent configured → fall back to best candidate, not 503).
- [ ] Implement; full core suite + clippy; commit `feat(core): review on maps candidates — one LLM choice, measured fallback`.

### Task 10: agent `reviewer` — chooser without tools

**Files:** `agent/zeroclaw.toml`, `agent/skills/reviewer.md`, `crates/rustmad-core/tests/agent_template.rs`.

- [ ] Tests (RED first): `reviewer_has_no_tools` (allowed_tools and auto_approve empty, all 15 public tools excluded, `max_tool_iterations = 1`); skill states the `{"choice", "why"}` contract.
- [ ] Implement; commit `feat(agent): reviewer chooses one candidate, no tools`.

### Task 11: redeploy and acceptance (user's word given 2026-12-05)

- [ ] Build in `aaaeo`, install maps (`aaaeq`) and core (`aaael`) with backups `.bak-pre-maps-ai-2`; PATCH the reviewer profile live; copy the skill.
- [ ] Modlniczka case: verdict `better` or `no_better_found` within 30 s; record numbers in spec §9.
