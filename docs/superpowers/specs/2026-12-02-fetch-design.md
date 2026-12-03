# rustmad fetch — one download queue for the whole project (design)

Date: 2026-12-02. Status: approved; built in plans fetch-1 (service), fetch-2 (install), fetch-3 (maps). "**Claude's call**" marks a choice
the user did not make; it can be challenged.

## 1. Intent

An empty rustmad install is filled from the internet: wiki (ZIM), maps, later sea data,
models and more. If several components download at the same time, they fill the internet
channel and all of them crawl. **All downloads of the project go through one queue, one at
a time.** Components ask for a download over MQTT and get "done: the file is at this path"
back over MQTT.

Success: the user selects maps regions, adds Hungary while Croatia is still downloading,
and starts a ZIM download; nothing is refused, the downloads run one after the other, and
each shows done/total, percent and time left.

## 2. Goals

- A new component `rustmad-fetch` under the component contract v1, installed the same way
  in Docker, local and FreeBSD modes.
- Two workers (user): (1) the **listener** takes requests from MQTT and adds them to the
  queue; (2) the **runner** takes one task at a time, downloads the file by its link into
  the shared storage, publishes progress, and on success publishes "the file from link X
  is at path Y".
- Any source (user): `http`, `https`, `ftp`, `sftp`, `scp` — any host.
- Two task kinds (user, option A): `download` (the runner fetches a link) and `turn` (the
  channel is handed to a component that runs its own network tool — `versatiles` for map
  tiles — and gives it back).
- Progress for every task: bytes done/total, percent, ETA (project rule).
- The queue survives a restart; a cut download resumes where it stopped.
- The queue is visible to the user (page "Downloads") and to the assistant (MCP, read only);
  the user can cancel a task.
- Maps use the queue: PBF files are `download` tasks, tile cuts are `turn` tasks; new regions
  selected during a job are added, not refused with 409.

## 3. Non-goals

- Parallel downloads, priorities, bandwidth scheduling between tasks (one at a time, FIFO).
- Torrents, mirrors, checksum catalogs.
- ZIM download UI in the core — the next part, built on this service.
- Uploads (the queue only downloads).

## 4. Anti-goals

- Two downloads run at the same time.
- A finished download is never reported (a requester waits forever).
- A component that took a turn and died holds the channel forever.
- A password or a key appears in an MQTT message, in the queue file, in a log or on a
  process command line (`ps`).
- A file lands outside the requester's storage section (`..`, absolute path, link).
- A half-written file is reported as done.

## 5. Constraints

- Contract v1: own process, own config `fetch.toml`, MQTT account `rustmad`, only
  `rustmad/…` topics, presence (manifest, LWT, `online`).
- Light stack: Rust; external tool `curl` (checked at install: version and the `sftp`/`scp`
  protocols in `curl -V`).
- English code comments and docs (Russian copies in `docs/ru/`), UI texts in locale
  catalogs, TDD.
- **Trust (user):** any host and protocol is allowed. The only gate is the MQTT account:
  whoever has the `rustmad` broker password can make the server download any link, also
  from the home network. Written down as the user's decision.

## 6. Approaches

| Option | Trade-off | Decision |
|---|---|---|
| **Rust service that runs `curl` per task** (`rustmad-proc` process group) | One proven tool for all protocols, resume with `-C -`, retries. Our code: queue, MQTT, progress (file size on disk once a second; total from a `curl -I` probe). Needs `curl` with ssh support. | **chosen (user)** |
| Pure Rust clients (`reqwest`, `suppaftp`, `russh-sftp`) | Exact progress, no external tool; about three times the code; own resume, redirects, ssh; maturity check needed. | rejected |
| Queue inside the core | User wants a separate service; the core stays small. | rejected (user) |

Turn handling — **option A (user):** a `turn` task holds the channel while a component runs
its own tool. Rejected: B (tiles bypass the queue → channel contention), C (fetch runs
`versatiles` → fetch must know about maps).

## 7. Design

### 7.1 Component

- Crate `crates/rustmad-fetch`, binary `rustmad-fetch`, config `fetch.toml`; uses
  `rustmad-component` (presence, token layer, MCP skeleton) and `rustmad-proc`.
- Manifest: `id = "fetch"`, menu item "Downloads" (key **`d`** if free — **Claude's call**),
  page, MCP path, events `progress`, `done`, `failed`, `turn`, `queue`.
- HTTP (component token, for the page and the core): `GET /api/queue`,
  `DELETE /api/tasks/{id}` (cancel); page fragment `/ui/` with the queue table and cancel buttons; `/health` open.
- MCP (read only): `fetch_queue` — the queue with progress.

### 7.2 Storage

- One storage root (`fetch.toml: root`). Each requester has a section `<root>/<requester>/`.
  A request names `dest`, a path relative to the section; the file lands at
  `<root>/<requester>/<dest>`. The "done" message gives `dest` back — the requester sees its
  section at its own mount (Docker bind mount of `<install>/data/<requester>`; FreeBSD nullfs
  of the storage section; local: the same directory).
- `dest`: relative, no `..`, no empty parts, ≤ 255 bytes; the parent directory is created;
  the final path must stay inside the section after resolving links (checked before write
  and before rename). Otherwise the request is rejected (`failed`, reason).
- Write to `<dest>.part`, rename to `<dest>` only after curl exits 0 and the size matches the
  probe's total (when known).

### 7.3 MQTT protocol (**Claude's call**, topic names may change)

Requests (QoS 1, not retained): `rustmad/fetch/requests/<requester>` — `<requester>` is a
component id; the body:

```json
{"op": "download", "ref": "maps:pbf:croatia", "url": "https://…/croatia-latest.osm.pbf",
 "dest": "pbf/croatia.osm.pbf"}
{"op": "turn", "ref": "maps:tiles:croatia", "label": "map tiles: Croatia", "bytes": 812000000}
{"op": "release", "ref": "maps:tiles:croatia", "ok": true}
{"op": "progress", "ref": "maps:tiles:croatia", "done": 4000000, "total": 812000000}
{"op": "cancel", "ref": "maps:pbf:croatia"}
```

- `ref` is chosen by the requester, unique within the requester; a second `download` with
  the same `ref` while the first is queued or running is ignored (idempotent re-send after a
  restart). A finished `ref` can be requested again.
- `ref`: `[A-Za-z0-9._:-]{1,96}` (it is also a topic level).
- Task state for the requester (QoS 1, **retained**): `rustmad/fetch/tasks/<requester>/<ref>`
  — `{"ref", "state": "queued"|"running"|"turn"|"done"|"failed"|"cancelled", "dest"?,
  "bytes"?, "reason"?, "ts"}`. `turn` means "the channel is yours now". Retained, so a
  requester that restarts or missed a message subscribes to
  `rustmad/fetch/tasks/<requester>/+` and gets the last state of every task — no separate
  recovery path (**Claude's call**). When a finished task is dropped from the queue (after
  7 days) its retained message is cleared (empty body).
- Progress and queue changes for pages: contract events `rustmad/fetch/events/progress`
  (`ref`, requester, label, done, total, percent, ETA) and `…/events/queue` (QoS 0, may be lost).
- `rustmad-component` gains a general MQTT API used by fetch and by requesters:
  `Presence::subscribe(filter) -> tokio::sync::mpsc::Receiver<(String, Vec<u8>)>` (re-subscribed
  after a reconnect) and `Presence::publish(topic, body, qos, retain)` (only `rustmad/…`).
- The contract document (§6) gets the `fetch` topics.

### 7.4 Queue and workers

- Queue file `<state dir>/queue.json` (atomic write), tasks: id, requester, ref, kind,
  url, dest, label, state (`queued`, `running`, `done`, `failed`, `cancelled`), bytes done,
  total, times, reason. Finished tasks are kept 7 days for the page (**Claude's call**).
- Listener: subscribes `rustmad/fetch/requests/+` and `rustmad/components/+/status`;
  validates, appends, replies `queued`.
- Runner: one task at a time, FIFO.
  - `download`: probe the total with `curl -I` (unknown total → no percent and no ETA), run
    `curl` with resume, retries (`--retry 5`), low-speed abort, `--limit-rate` from config
    (optional); progress from the `.part` size once a second; publish `progress` every 2 s.
  - `turn`: reply `turn`, then wait for `release` (or `cancel`). The requester sends
    `progress` messages during the turn; the runner republishes them as its own progress.
    The turn ends when the requester's status becomes `offline` (LWT) or no `progress`
    arrives for 10 min (**Claude's call**) — then the task is `failed` ("component went
    away") and the next task starts.
- Restart: a `running` download becomes `queued` again (resumes from `.part`); a `running`
  turn becomes `queued` again and the requester gets a new `turn` when its time comes.
- Cancel (page, MCP is read only, or the requester): kills the curl process group, removes
  `.part`, replies `cancelled`.

### 7.5 Credentials

- `fetch.toml` `[[credentials]]` per host: `host`, `user`, and `password_file` or
  `key_file` (files mode 600, not in the repository). Never in MQTT or the queue.
- Passed to curl through a config file on stdin (`curl -K -`), not on the command line;
  logs show the URL without user info.

### 7.6 Maps on the queue

- PBF download: a `download` task per region (`dest = pbf/<region>.osm.pbf`); the graph
  build starts when every selected region's PBF is `done`.
- Tile cut: a `turn` task per region; on `turn` the maps job runs `versatiles` as today and
  sends `progress` and `release`.
- Selection during a job: new regions are added to the running job (queued tasks); a removed
  region's queued tasks are cancelled; its files are removed after the job, as today. No 409
  for a new selection.
- `rustmad-fetch` is required for maps: the installer adds it whenever a component is
  installed (**Claude's call**). Maps without a reachable fetch service: the job waits and
  the page says "download service is offline".

### 7.7 Install

- `rustmad-install` (Docker, local) and the FreeBSD installer add `fetch` with its own
  token, `fetch.toml`, the registry entry and the storage mounts; Docker: service `fetch`
  from `deploy/docker/fetch.Dockerfile` (with `curl`), bind mount `<install>/data` as the
  root; maps keeps `<install>/data/maps` (same files).
- The installer checks `curl -V` for `sftp` and `scp`; missing → a warning, not a refusal.

## 8. Left to the builder

- Event payload fields beyond those named; page layout in the existing theme.
- curl flags beyond resume, retries, low-speed abort and rate limit.
