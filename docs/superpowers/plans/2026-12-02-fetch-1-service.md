# Fetch 1 — the `rustmad-fetch` service — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A working component `rustmad-fetch`: MQTT requests → persistent FIFO queue → one `curl` download or one granted turn at a time → retained task states and progress events; HTTP queue/cancel, page, read-only MCP.

**Architecture:** Pure modules (`task`, `queue`, `store`, `curl`) under a runner loop that talks to the outside through a `Bus` trait (MQTT in production, a recorder in tests). The listener turns MQTT messages into queue changes and wakes the runner (`tokio::sync::Notify`).

**Tech Stack:** Rust, tokio, axum 0.8, rumqttc 0.25 (through `rustmad-component`), `curl` CLI via `rustmad-proc`.

**Spec:** `docs/superpowers/specs/2026-12-02-fetch-design.md`.

Later plans: Fetch 2 — install in Docker/local/FreeBSD; Fetch 3 — maps on the queue.

## Global Constraints

- Only `rustmad/…` topics; client id `rustmad-fetch`.
- Requests: `rustmad/fetch/requests/<requester>` (QoS 1). Task state: `rustmad/fetch/tasks/<requester>/<ref>` (QoS 1, retained). Events: `rustmad/fetch/events/progress`, `…/events/queue` (QoS 0).
- `ref`: `[A-Za-z0-9._:-]{1,96}`. Requester: a component id (`rustmad_component::manifest::is_component_id`).
- Schemes allowed: `http`, `https`, `ftp`, `ftps`, `sftp`, `scp` (**`file:` refused**: it would copy server files — Claude's call, within "any remote source").
- `dest`: relative, no `..`/empty/`.` parts, no leading `/`, ≤ 255 bytes, final path inside `<root>/<requester>/` after resolving links. Writes go to `<dest>.part`; rename only after curl exit 0 and size == probed total (when known).
- Secrets never on a command line, in MQTT, in `queue.json` or logs: curl reads them from a config on stdin (`-K -`).
- Turn ends: `release`, `cancel`, requester status `offline`, or 10 min without a turn `progress`.
- Finished tasks kept 7 days, then dropped and their retained topic cleared (empty body).
- Progress: done/total, percent, ETA (`progress` event every 2 s while running).
- English comments; UI texts in `locales/en.toml` + `ru.toml`; TDD; `cargo clippy --all-targets -D warnings` clean. Branch `maps-3`, no push.

## Review Focus

- A request with a duplicate `ref` while queued/running → ignored, no second task (test in Task 4).
- A restart while a download runs → task back to `queued`, resumes from `.part` (Task 4 recover test; Task 5 resume test).
- curl exits 0 but the file is shorter than the probe total → `failed`, `.part` kept for resume, never `done` (Task 5).
- A requester goes `offline` during its turn → turn `failed`, next task starts (Task 6).
- `dest` via a symlink inside the section pointing outside → rejected (Task 3).

---

### Task 1: `rustmad-component` — general subscribe and publish

**Files:** Modify `crates/rustmad-component/src/presence.rs`; Test `crates/rustmad-component/tests/presence.rs`.

**Interfaces — Produces:**
- `pub fn subscribe(&self, filter: &str) -> Result<tokio::sync::mpsc::Receiver<(String, Vec<u8>)>, String>` — filter must start with `rustmad/`; re-subscribed after every ConnAck; channel capacity 256 (full → message dropped with one log line).
- `pub async fn publish(&self, topic: &str, body: Vec<u8>, qos: u8, retain: bool) -> Result<(), String>` — topic must start with `rustmad/` and have no `+`/`#`; uses `try_publish` (no wait without a broker); `qos` 0/1.

- [ ] **Step 1:** Test `subscribe_and_publish_roundtrip` (existing embedded rumqttd helper): component A subscribes `rustmad/fetch/requests/+`, a plain rumqttc client publishes `{"x":1}` to `rustmad/fetch/requests/maps` → A receives `("rustmad/fetch/requests/maps", b"{\"x\":1}")` within 5 s. Test `publish_retained_seen_by_late_subscriber`: A publishes retained to `rustmad/fetch/tasks/maps/r1`; a client subscribing later gets it. Test `foreign_topic_refused`: `subscribe("other/#")` and `publish("x/y", …)` → `Err`.
- [ ] **Step 2:** Run `cargo test -p rustmad-component --test presence` — FAIL.
- [ ] **Step 3:** Implement: keep a `Arc<Mutex<Vec<(String, mpsc::Sender<…>)>>>` of subscriptions; the event loop re-subscribes all on ConnAck and routes each `Publish` to every sender whose filter matches (MQTT `+`/`#` matching helper `fn topic_matches(filter, topic) -> bool`, unit-tested).
- [ ] **Step 4:** Run — PASS; clippy.
- [ ] **Step 5:** Commit `feat(component): general MQTT subscribe and publish`.

### Task 2: `rustmad-proc` — stdin for a group process

**Files:** Modify `crates/rustmad-proc/src/lib.rs`; Test `crates/rustmad-proc/tests/` (existing file).

**Interfaces — Produces:** `pub fn spawn_group_with_stdin(program: &Path, args: &[&OsStr], stdin: Vec<u8>) -> Result<GroupChild, ProcError>` — writes `stdin` then closes it; otherwise as `spawn_group`. Also `pub fn id(&self) -> Option<u32>` not needed — skip.

- [ ] **Step 1:** Test `stdin_reaches_the_child`: run `sh -c 'cat > "$1"' sh <tmpfile>` with stdin `b"secret"` → file content `secret`.
- [ ] **Step 2:** FAIL → **Step 3:** implement (share the spawn body with `spawn_group`; stdin piped, written from a spawned task) → **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(proc): spawn a process group with stdin`.

### Task 3: Crate skeleton, config, task and destination rules

**Files:** Create `crates/rustmad-fetch/{Cargo.toml, src/lib.rs, src/config.rs, src/task.rs, src/store.rs}`; add to workspace `members`; Test `crates/rustmad-fetch/tests/{config.rs, task.rs, store.rs}`.

**Interfaces — Produces:**
- `config::Config { listen: String /* default 0.0.0.0:8097 */, base_url: String, token: String, root: PathBuf, state_dir: PathBuf, curl: PathBuf /* default "curl" */, limit_rate: Option<String>, mqtt: Option<MqttSection>, credentials: Vec<Credential> }`, `Credential { host: String, user: String, password_file: Option<PathBuf>, key_file: Option<PathBuf> }`; `config::load(path) -> Result<Config, String>` (token ≥ 32 chars, exactly one of password_file/key_file).
- `task::Request` (serde, tag `op`): `Download { r#ref, url, dest, label: Option<String> }`, `Turn { r#ref, label, bytes: Option<u64> }`, `Release { r#ref, ok: bool }`, `Progress { r#ref, done: u64, total: Option<u64> }`, `Cancel { r#ref }`.
- `task::parse_request(requester: &str, body: &[u8]) -> Result<Request, String>` — validates requester id, `ref`, url scheme, `dest` syntax.
- `task::Task { id: u64, requester, r#ref, kind: Kind /* Download{url,dest} | Turn{bytes} */, label, state: State /* Queued|Running|Turn|Done|Failed|Cancelled */, done: u64, total: Option<u64>, created: i64, started: Option<i64>, finished: Option<i64>, reason: Option<String> }` (serde).
- `task::state_message(&Task) -> serde_json::Value` = `{"ref","state","dest"?,"bytes"?,"reason"?,"ts"}` (state names lowercase; `Turn` → `"turn"`).
- `store::target(root: &Path, requester: &str, dest: &str) -> Result<PathBuf, String>` — creates parents, canonicalizes the parent and checks it is under `canonicalize(root/requester)`; refuses an existing symlink at the final path.
- `store::part(p: &Path) -> PathBuf` (`<p>.part`).

- [ ] **Step 1:** Tests: config defaults and refusals; `parse_request` accepts each op, refuses `file:///etc/passwd`, `ref` with `/`, `dest` `../x`, `/abs`, `a//b`, 256-byte dest, requester `Bad_Id`; `state_message` for done includes `dest` and `bytes`; `store::target` refuses a symlinked directory inside the section pointing to `/tmp/elsewhere`, accepts `pbf/a.osm.pbf` and creates `pbf/`.
- [ ] **Step 2:** FAIL → **Step 3:** implement → **Step 4:** PASS, clippy.
- [ ] **Step 5:** Commit `feat(fetch): crate, config, request and destination rules`.

### Task 4: Persistent queue

**Files:** Create `crates/rustmad-fetch/src/queue.rs`; Test `tests/queue.rs`.

**Interfaces — Produces:** `Queue::open(state_dir) -> Result<Queue, String>` (reads `queue.json`; `Running`/`Turn` → `Queued`); `add(&mut self, requester, Request::Download|Turn, now) -> Option<&Task>` (None = duplicate active ref); `next_queued(&self) -> Option<u64>`; `get/get_mut(id)`; `find(requester, ref) -> Option<u64>` (active first, else latest); `active() -> Option<u64>` (Running/Turn); `prune(now) -> Vec<(String, String)>` (requester, ref of tasks finished > 7 days ago, removed); `save(&self) -> Result<(), String>` (write `queue.json.tmp`, rename); `list(&self) -> &[Task]`. Ids grow from the max on disk.

- [ ] **Step 1:** Tests: `duplicate_active_ref_ignored`; `done_ref_can_be_requested_again`; `fifo_order`; `reopen_turns_running_into_queued` (save with Running, open → Queued, same id); `prune_after_seven_days`.
- [ ] **Steps 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(fetch): persistent FIFO queue`.

### Task 5: curl download

**Files:** Create `crates/rustmad-fetch/src/curl.rs`; Test `tests/curl.rs` (axum + `tower-http` `ServeDir` with Range support as the test server, dev-dependency).

**Interfaces — Produces:**
- `curl::config_text(url: &str, creds: Option<&Credential>, limit_rate: Option<&str>) -> Result<String, String>` — curl `-K` config: `url = "…"`, `user = "u:p"` (password read from file) or `user = "u:"` + `key = "…"`; quoted with curl config escaping. Credential chosen by URL host (exact match).
- `curl::probe(curl: &Path, cfg_text: &str) -> Result<Option<u64>, String>` — `curl -sSIL -K -`; total = last `Content-Length` header (case-insensitive).
- `curl::download(curl: &Path, cfg_text: &str, part: &Path, cancel: &tokio_util::sync::CancellationToken) -> Result<(), String>` — args `-sS -L --fail -C - --retry 5 --retry-delay 5 --speed-limit 1 --speed-time 120 -o <part> -K -`; cancel → kill the group, `Err("cancelled")`.
- `curl::finish(part: &Path, target: &Path, total: Option<u64>) -> Result<u64, String>` — size check then rename; returns bytes.

- [ ] **Step 1:** Tests: `config_has_no_secret_on_args` (secret only in the config text; the arg list built by a pure `curl::args(part)` has no secret); `probe_reads_length`; `download_then_finish` (a 300 KB file → target equal bytes, no `.part`); `resume_from_part` (pre-write first 100 KB into `.part`, download → full file; server log shows a `Range` request); `short_file_is_not_done` (`finish` with total larger than the file → Err, `.part` kept); `cancel_kills` (a slow route that streams 1 byte/100 ms; cancel after 200 ms → `Err("cancelled")` within 2 s).
- [ ] **Steps 2–4:** FAIL → implement → PASS (needs `curl` on PATH).
- [ ] **Step 5:** Commit `feat(fetch): curl download with resume, probe and size check`.

### Task 6: Runner and listener

**Files:** Create `crates/rustmad-fetch/src/runner.rs`; Test `tests/runner.rs` (a `RecBus` recording calls; the Task 5 test server).

**Interfaces — Produces:**
- `trait Bus: Send + Sync { fn task_state(&self, requester: &str, r#ref: &str, body: Option<serde_json::Value>); fn event(&self, name: &str, data: serde_json::Value); }` (`None` body = clear retained).
- `Service::new(cfg: Arc<Config>, queue: Queue, bus: Arc<dyn Bus>) -> Arc<Service>`; `Service::handle(&self, requester: &str, req: Request)` (listener entry: add / release / progress / cancel); `Service::requester_offline(&self, requester: &str)`; `Service::cancel(&self, id: u64) -> bool` (HTTP); `Service::snapshot(&self) -> Vec<Task>`; `Service::run(self: Arc<Self>)` (the runner loop; `Notify` wake; turn idle timeout from `Service::with_turn_timeout(Duration)` for tests, default 600 s).
- Runner: picks `next_queued`; Download → state `running` (retained), probe, download with a 1 s size ticker → `progress` event every 2 s `{requester, ref, label, done, total, percent, eta_secs}`; success → `done` with `dest`, `bytes`; error → `failed` with reason. Turn → state `turn`; waits for release/cancel/offline/timeout; `release ok:true` → `done`, `ok:false` → `failed`.
- Every queue change → `queue` event `{queued, running_ref}`; prune once an hour.

- [ ] **Step 1:** Tests: `one_at_a_time` (two downloads; the second becomes `running` only after the first is `done` — order of RecBus states); `done_message_has_dest_and_bytes`; `turn_granted_after_download_and_released`; `turn_offline_fails_and_next_starts`; `turn_idle_timeout` (timeout 200 ms); `cancel_running_download` (`.part` removed, state `cancelled`); `progress_event_has_percent_and_eta` (slow route).
- [ ] **Steps 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(fetch): runner — one task at a time, turns, cancel, progress`.

### Task 7: Component wiring — MQTT, HTTP, page, MCP, main

**Files:** Create `crates/rustmad-fetch/src/{mqtt.rs, http.rs, ui.rs, mcp.rs, manifest.rs, main.rs}`, `locales/{en,ru}.toml`, `static/fetch.js`, `static/fetch.css`; Modify `docs/component-contract.md` (§6 fetch topics) and `docs/ru/component-contract.md`; Test `tests/{http.rs, mqtt_e2e.rs}`.

**Interfaces:**
- `mqtt::PresenceBus(Arc<Presence>)` implements `Bus` (`task_state` → `publish(tasks topic, body, 1, true)`; `None` → empty retained).
- `mqtt::listen(presence, service)`: subscribes `rustmad/fetch/requests/+` and `rustmad/components/+/status`; requester = third topic level; `offline` → `requester_offline`.
- HTTP (token): `GET /api/queue` → `Vec<Task>` (no secrets: tasks hold none); `DELETE /api/tasks/{id}` → 204 / 404; `/ui/` fragment: table (requester, label or dest, state, progress bar, ETA, cancel button) refreshed by `/c/fetch/events` SSE and `GET /api/queue`; `/static/{name}`; `/health` open.
- Manifest: id `fetch`, menu "Downloads"/"Загрузки" key `d` (check the core's used keys first; else pick a free letter and say so), events `progress`, `queue`.
- MCP: `fetch_queue` (read only) → one line per task: `"{state} {label} — {percent}% , {eta}"`.
- `main.rs`: `rustmad-fetch [config]` (default `/usr/local/etc/rustmad/fetch.toml`), starts presence, listener, runner, HTTP; logs URLs without user info.

- [ ] **Step 1:** Tests: `http_queue_and_cancel` (token required, 401 without); `fragment_no_inline_script`; `catalogs_have_the_same_keys`; `mqtt_e2e` (embedded rumqttd: publish a download request for the test server file to `rustmad/fetch/requests/maps` → retained `rustmad/fetch/tasks/maps/<ref>` reaches `done` with `dest`; the file exists under `<root>/maps/`).
- [ ] **Steps 2–4:** FAIL → implement → PASS; workspace tests and clippy.
- [ ] **Step 5:** Commit `feat(fetch): MQTT, HTTP, Downloads page, MCP, binary; contract §6 fetch topics`.
