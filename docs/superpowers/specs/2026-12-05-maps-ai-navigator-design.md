# Maps + LLM: the navigator reviews a route (and one LLM switch for everything)

Status: draft for approval, 2026-12-05. Approach 1 chosen by the user.

## 1. Intent

The user builds a land route in the maps UI with route settings (road class levels, avoid
people, chokepoints). The router follows weights, not intent: in the Modlniczka →
45.0149, 14.8999 case (motorway/trunk/primary/ferry forbidden, people "strong") it still
ran along major roads, and the user had to fix it with via-points by hand (`522730e`).

Goal: a button on the map asks an LLM agent to review the route **against the chosen
settings** and propose a safer, more fitting route. "Safe" here means what the settings
say: away from people and major roads, no needless chokepoints (bridges, tunnels, borders,
dams, tolls). The LLM proposes, the tools verify, the user decides.

llama.cpp is much faster than Ollama, and an agent loop makes several LLM calls, so the
LLM provider must be switchable for every chat use in one place.

## 2. Goals, non-goals, anti-goals

Goals:
- G1. `route_report`: per-stretch facts the model can reason about.
- G2. Agent `navigator` in ZeroClaw with read-only maps tools; button "Review with AI" on
  the map; old and new route side by side; "Accept" replaces the points.
- G3. Named LLM providers; one setting in Operations switches core chat calls and every
  ZeroClaw agent.

Non-goals (this part):
- Sea routes. Second stage: the navigator proposes waypoints round hazards and verifies
  them with `sea_check`. The report format below leaves room for it.
- Embeddings on llama.cpp. Embeddings stay on `provider.base_url` (Ollama); changing them
  needs a recall check and maybe a reindex.
- Free-text chat on the map (B from the conversation). The request field is one optional
  line of wishes ("go through Milna"), not a conversation.

Anti-goals (a failure even if it works):
- The model draws a route "from its head": every proposal is re-routed and re-measured by
  core; numbers shown to the user never come from the model's text.
- A proposal silently changes the route, the settings or the global blockages.
- A proposal that is worse by the user's own settings is shown as better.
- An operator-level tool (write, settings) becomes reachable from the maps button.

## 3. Current state (what this touches)

- Maps: `POST /api/route` (points ≤ 25, `Settings`: `motorway, trunk, primary, ferry,
  tunnel, bridge, track, people` as levels), `POST /api/route/report` (route +
  chokepoints), MCP tools `route, sea_check, sea_places, blockages, block_add,
  block_remove`. People-km and towns entered exist only in `examples/route_dbg.rs`.
- Core exposes component tools on `/mcp` as `<component>_<tool>` (`maps_route`); ZeroClaw
  sees them as `rustmad__maps_route`. The maps UI calls `/c/maps/api/*` through core
  (access as `/ops/*`).
- Core talks to ZeroClaw over `GET /ws/chat?agent=&session_id=` (`chat.rs`,
  `ChatClient`). Public chat → agent `assistant` (library tools only); Operations → agent
  `operator`. `zeroclaw_agent` is not changeable over the network.
- Providers: core `[provider] base_url, model, api_key` + `chat_base_url, chat_api_key`
  (branch `core-chat-provider`). ZeroClaw: `[providers.models.<family>.<alias>]` with
  `uri`, `model`; each agent has `model_provider`. ZeroClaw has `PATCH /api/config` (JSON
  Patch) and `/api/config/reload-status`.

## 4. Design

### 4.1 `route_report` (maps)

Extend `POST /api/route/report` and add MCP tool `route_report` with the same input as
`route` (points, settings). Output, per route and per stretch (stretch = run of arcs with
the same road class, merged when shorter than 500 m):

- totals: `time_min`, `length_km`, `people_km`, km by road class, counts of chokepoints by
  kind;
- `towns`: places of 2 000+ whose inner half-zone the route enters (name, population,
  km inside, entry point);
- `stretches`: `{from_km, to_km, class, people_km, start [lon,lat], end [lon,lat],
  violates: ["motorway forbidden", "people strong"...]}`; `violates` lists the settings a
  stretch breaks or strains (class at level forbid/strong, people closeness at level
  strong);
- `chokepoints` as today.

People-km = the `route_dbg` definition, moved into the library (`route::people_km`) and
covered by tests. Limits: output ≤ 200 stretches (merge the shortest first); text form for
MCP ≤ 4 KB.

### 4.2 Agent `navigator` (ZeroClaw)

- New agent in `agent/zeroclaw.toml` (and the live config): `model_provider` = the active
  provider, `mcp_bundles = ["maps_read"]`, `auto_approve = allowed_tools =
  [maps_route, maps_route_report, maps_sea_check, maps_sea_places, maps_blockages]`
  (prefixed `rustmad__`). No write tools, no library tools in this part.
- Skill `agent/skills/navigator.md`: method — read the report; find stretches that violate
  the settings; try at most 4 candidate changes (via-points beside the stretch, swap a
  chokepoint, settings one level stricter); verify each with `maps_route_report`; keep
  only candidates better on the user's priorities; answer with one JSON block:

  ```json
  {"points": [[lon,lat],...], "settings": {...}, "why": ["...", "..."]}
  ```

  or `{"points": null, "why": ["the route already fits the settings: ..."]}`.
- Tool budget per review: 12 tool calls (ZeroClaw risk profile), wall time 120 s (core).

### 4.3 Core endpoint `POST /maps/review`

- Auth as `/c/maps/api/*`. Body: `{points, settings, wish?}` (`wish` ≤ 300 chars).
- Core asks agent `zeroclaw_nav_agent` (config, default `navigator`, not changeable over
  the network) in a fresh session: the route, the settings in words, the wish.
- Core takes the last JSON block of the answer, validates it (≤ 25 points, coordinates in
  range, settings keys known, levels valid). One retry with "answer only the JSON" on a
  parse failure.
- Core calls maps `route/report` itself for the old and the new route and returns
  `{old: report, new: report, why, model}`. The model's numbers are dropped.
- "Better" is decided by core, not by the model: compare by the settings' priorities —
  first fewer violations, then people-km, then chokepoints, then time; if the new route is
  not better on the first criterion that differs, the answer says so
  (`verdict: "not_better"`) and the UI shows no "Accept" as the default action.
- Errors: agent unavailable → 502 with the chat error text; no JSON after retry → 502
  "the navigator gave no proposal"; routing error on the proposal → `verdict: "invalid"`.

### 4.4 Maps UI

- Route panel: button "Review with AI" (enabled when a route is built), optional wish line.
- While waiting: progress text, Cancel.
- Result: the new route drawn beside the old one (different colour, dashed old); a table
  old/new — time, length, people-km, violations, chokepoints, towns; the `why` lines.
- "Accept" replaces the points (and settings, if changed) and rebuilds; "Discard" removes
  the proposal. Nothing changes before "Accept".
- All texts through the locales (en, ru, pl, de).

### 4.5 One LLM switch

- Core config:

  ```toml
  [llm]
  active = "llamacpp"
  [llm.providers.ollama]
  base_url = "http://<pc>:11434"
  model = "qwen4:35b-a3b-q4_K_M"
  zeroclaw_provider = "ollama.home"
  [llm.providers.llamacpp]
  base_url = "http://<pc>:8080"
  model = "unsloth/Qwen4-35B-A3B-GGUF:Q4_K_M"
  zeroclaw_provider = "llamacpp.pc"
  ```

  When `[llm]` is present, the active entry replaces `chat_base_url`/`chat_api_key`/
  `provider.model` for chat calls; `[provider]` stays for embeddings. Without `[llm]`,
  behaviour is as today. API keys per entry (`api_key`), never sent to another entry's URL.
- Operations setting `llm.active` (kind: one of the configured names). URLs are not
  editable over the network (as `provider.base_url` today).
- On change, core: (1) switches its translator, curator and web summarizer at once
  (behind an `RwLock`, no restart); (2) sends ZeroClaw `PATCH /api/config` setting
  `model_provider` of every agent listed in `zeroclaw_agents` (default `assistant,
  operator, navigator`) to the entry's `zeroclaw_provider`; (3) polls
  `/api/config/reload-status`; (4) writes `llm.active` to `rustmad.toml`. If (2)–(3) fail,
  core keeps its own switch, reports "ZeroClaw not switched: <reason>" and the services
  list shows the mismatch.
- Services list: `llm` shows the active name and its status; a second line shows
  ZeroClaw's provider per agent when it differs.
- The ZeroClaw provider blocks themselves are set up once by the installer / by hand
  (`zeroclaw providers create models llamacpp pc` + `uri`, `model`).

## 5. Constraints

- English code, docs and default UI; Russian in `docs/ru/` and locales.
- Secrets never in argv or logs; ZeroClaw token from the config file as today.
- The pre-push hook blocks home-network data: examples use `<pc>` / `localhost`.
- Token economy: few subagents; final whole-branch review only.
- Live changes on jails (ZeroClaw config, core binary, `rustmad.toml`) only with the
  user's word at deploy time; backups `.bak-pre-maps-ai`.

## 6. Approaches considered

1. **Agent `navigator` in ZeroClaw** — chosen by the user. Reuses the agent runtime,
   tool permissions and the provider switch; costs a JSON-parsing step with one retry.
2. LLM loop inside core — strict output, but a second agent engine and a second place for
   permissions and providers.
3. Optimizer without LLM, LLM only explains — fast and predictable, but not flexible: it
   cannot take the user's wishes or library knowledge into account.

## 7. Calls made by Claude (check these)

- Land first; sea in the next part.
- Proposals change only points and settings in this part; blockages (global state) are
  out — the agent can read them, not add them.
- "Better" is judged by core in a fixed order (violations → people-km → chokepoints →
  time), not by the model.
- Stretch merge length 500 m; towns from 2 000 inhabitants; ≤ 4 candidates, ≤ 12 tool
  calls, 120 s per review.
- The `[llm]` table replaces `chat_base_url` for chat; `chat_base_url` stays working when
  `[llm]` is absent.
- ZeroClaw is switched by core through `PATCH /api/config`; to be proven in a spike first
  (hot reload of `model_provider` without a restart, the token's rights for `/api/config`).
  Risk: ZeroClaw admin endpoints are loopback-only today. If `/api/config` is one of them,
  fallback: a tiny root-owned helper in the ZeroClaw jail (`rustmad-zc-switch <name>`,
  allow-list of provider names, run by the `operator` agent's ops skill or by hand);
  core then reports "ZeroClaw: switch by the helper" instead of patching. Decided after
  the spike, before Task "switch".

## 8. Left to the builder

- Exact JSON Patch paths for ZeroClaw agents (from `zeroclaw config schema`).
- Stretch detection details; the wording of `violates`.
- Colours and layout details of the comparison table.
- The prompt text in `navigator.md`, tuned on the Modlniczka case and two more.

## 9. Acceptance

- Modlniczka → 45.0149, 14.8999 with the user's settings: the review proposes a route with
  fewer people-km or fewer violations than the router's, verified by core; "Accept" gives
  the same numbers as the table.
- A route that already fits gives `points: null` and no change.
- Switching `llm.active` in Operations changes the model answering in the public chat,
  Operations chat and the review, without restarting core or ZeroClaw.
- The navigator cannot call `block_add`, `library_ingest` or any ops tool.

## 10. Revision after the live acceptance (2026-12-05): candidates by core, the LLM chooses

Live result of §4.2 (agent loop): Qwen4-35B-A3B ignored the "at most 3 new points"
rule, built 10+ point chains across the map ("no route" with major roads forbidden), and
spent ~10 s per turn → 504 at 120 s. The user chose approach **A**: the maps component
builds and measures detour candidates; the LLM makes one choice.

### 10.1 Maps: `route_alternatives`

- `Router::alternatives(points, settings, judge, max) -> Vec<Candidate>`;
  `Candidate { points: Vec<[f64; 2]>, analysis: Analysis, label: String }`.
- Take the 2 violating stretches with the most people-km (ties: longer first). For each,
  take its middle point (between `start` and `end`) and place via points across the
  stretch direction at 5 km and 10 km to each side (4 per stretch). Insert each via point
  between the two user points where it adds the least straight-line detour. Candidates
  whose new point has no road within the snap radius or that do not route are dropped.
- Each candidate is analysed (routed with `settings`, judged by `judge`); at most `max`
  (8) are returned, in the order generated. `label`: "5 km west of km 120–134" style.
- MCP tool `route_alternatives` (read only; same arguments as `route_report` plus hidden
  `json`, `judge_settings`); the text form lists label + totals per candidate.

### 10.2 Core: `POST /maps/review`

1. Measure the old route (as now).
2. If it has no violations and there is no wish → `unchanged` (no LLM, no candidates).
3. Get candidates from maps (`judge_settings` = the user's settings). Keep those that
   `compare` judges `better`; sort best first by (violations, people-km, chokepoints,
   time).
4. No better candidate → `no_better_found` (or `unchanged` when the route has no
   violations), no LLM call.
5. Otherwise one LLM call to agent `reviewer`: the wish and the top 3 candidates (label +
   totals, numbers from maps). Answer: `{"choice": 1|2|3|null, "why": [...]}`. Core
   validates the index. `null` with a wish the candidates do not meet →
   `no_better_found` with the model's `why`.
6. The LLM is unavailable or answers no valid JSON (after one retry) → core takes the
   best candidate itself; `why` = ["chosen by measurement; the AI did not answer"].
7. Answer as before: `{verdict, old, new, proposal: {points, settings}, why, model}`;
   `proposal.settings` = the user's settings (candidates do not change settings).

### 10.3 Agent `reviewer`

- No tools (every /mcp tool excluded), `max_tool_iterations = 1`. The skill: choose the
  candidate that fits the settings and the wish best; words only in `why`.

### 10.4 Limits and non-goals

- A wish that names a place ("through Milna") is not turned into a candidate in this
  revision; the model may answer `null`. Next revision: `find_place` → a candidate.
- Settings-only proposals (a stricter level) are dropped from this revision.
- Review time target: ≤ 30 s (maps candidates + one LLM turn).

### 10.5 "Better" by kilometres (2026-12-05, user's decision)

Live run (Modlniczka): a via point splits stretches, so the count of violating stretches
rose (90 → 91–98) even for a candidate with fewer people-km. The first criterion is now
`totals.violation_km` (kilometres of violating stretches), then people-km, each lower by
at least 1 %; then chokepoints, then time. The count stays in the analysis for display.

## 11. Acceptance results (live, 2026-12-05)

- Modlniczka → 45.0149, 14.8999 (motorway/trunk/primary/ferry forbid, people strong),
  candidates by maps + one LLM choice (Qwen4-35B-A3B on llama.cpp): `better` in 18–20 s.
  Old: 1092.5 km, 1227 min, people-km 155.7, 833.2 km breaking settings (90 stretches).
  Chosen "5 km west of km 877–918": 1092.4 km, 1249 min, people-km 155.0, 814.5 km
  breaking settings (96 stretches). Small gain: the router with "people strong" is near
  its own optimum; one via point moves little on a 1 000 km route.
- Calibration note: "people strong" flags 833 of 1092 km (any 0.2 km at closeness ≥ 0.3).
  The flag is too sensitive to tell the user which stretches matter; tune before relying
  on the count or the km in the UI.
- `llm.active` ollama ↔ llamacpp in Operations: core and every ZeroClaw agent switched both
  ways without restarts; chats answer with the active model.
- The first agent-loop design (§4.2) failed live (approval stop, 10+ point chains, 504);
  replaced by §10.

### 11.1 After the second review and calibration (2026-12-05)

- People violations count only the km near people (`Stretch::hot_km`); road-class
  violations keep the whole stretch. Modlniczka: 833.2 → 216.8 km breaking settings of
  1092 km.
- Detours: no new border crossing, at most +25 % time; the longest violating stretches
  get the candidates; a slow model falls back to the measured best before the deadline.
- Review: `better` in 22.8 s — "10 km south of km 138–160": km breaking settings
  216.8 → 210.8, people-km 155.7 → 151.3, time 1227 → 1275 min.
