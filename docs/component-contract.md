# rustmad component contract, version 1

For component authors. A component can be written in any language. Rust helpers are in
the crate `crates/rustmad-component`. Example: the `hello` component
(`crates/rustmad-component/src/example.rs`).

Russian version: [docs/ru/component-contract.md](ru/component-contract.md).

## 1. Roles

| Role | What it does |
|---|---|
| Core (`rustmad-core`) | Keeps the component registry, checks access (session cookie, tokens), draws the header and menu, forwards requests to the component, runs the MCP gateway, forwards events to SSE. |
| Component | Serves a manifest, an HTTP API, page fragments, static files, an MCP server, events. |
| MQTT broker | Keeps the component manifest and status (retained), publishes the LWT, carries events. |
| Installer | Creates the jail, the token, the MQTT account, the entry in the core registry. |

A component does not know users. The core checks access. The component checks only the core token.

## 2. Life cycle

1. **Install.** The installer:
   - creates the component jail;
   - writes the component token and the MQTT password into the component config;
   - adds an entry to the core registry `/usr/local/etc/rustmad/components.toml`.
2. **Start.** The component:
   - connects to MQTT with the LWT `rustmad/components/<id>/status` = `offline` (retain, QoS 1);
   - publishes the manifest to `rustmad/components/<id>/manifest` (retain, QoS 1);
   - publishes `online` to `rustmad/components/<id>/status` (retain, QoS 1).
3. **Reconnect.** The component publishes the manifest and `online` again.
4. **Work.** The core forwards UI and agent requests to the component over HTTP.
5. **Failure.** The broker publishes the LWT `offline`. The menu item becomes "unavailable".
   Requests get 503.
6. **Stop.** The component publishes `offline` (retain) and closes the connection (DISCONNECT).
7. **Removal.** The installer publishes an empty manifest (retain). The core removes the menu
   item and the tools. The installer removes the registry entry and the account.

The core works without the broker. The menu comes from the cache `/var/db/rustmad/components.json`.
The status is "unknown". The core still tries to forward requests to such a component.

### Core registry entry

```toml
[[component]]
id = "hello"
base_url = "http://10.10.0.180:9000"
token = "<at least 32 characters>"
```

- File: `/usr/local/etc/rustmad/components.toml`, mode `640 root:rustmad`.
- An error in the file disables all components. The core keeps working and logs the reason.

## 3. Manifest (contract v1)

JSON, at most 64 KB. The core skips unknown fields.

<!-- manifest-example -->
```json
{
  "contract": 1,
  "id": "hello",
  "name": "Hello",
  "version": "0.1.0",
  "base_url": "http://10.10.0.180:9000",
  "health": "/health",
  "menu": [{ "label": "Hello", "path": "/", "key": "h", "order": 90 }],
  "ui": { "pages": "/ui", "static": "/static" },
  "mcp": { "path": "/mcp" },
  "events": [{ "name": "tick", "description": "Counter." }],
  "public": "/public"
}
```
<!-- manifest-example -->

| Field | Required | Rule |
|---|---|---|
| `contract` | yes | `1`. Any other value is rejected. |
| `id` | yes | `[a-z][a-z0-9-]{0,31}`. No `_`. Same as the `id` in the registry and in the MQTT topics. |
| `name` | yes | Name in the header, in the MCP instruction sections, in error messages. |
| `version` | yes | Component version. A change refreshes the MCP cache in the core. |
| `base_url` | yes | `http://` or `https://`. Must match `base_url` in the registry (a trailing `/` does not matter). |
| `health` | yes | Path, starts with `/`. Open without a token. |
| `menu[]` | no | Menu items, see below. |
| `ui.pages` | no | Prefix of page fragments, starts with `/`. |
| `ui.static` | no | Prefix of static files, starts with `/`. |
| `mcp.path` | no | Path of the MCP server, starts with `/`. No field — no tools. |
| `events[]` | no | Event names and descriptions (for documentation). |
| `public` | no | Prefix of open files (for example map tiles), starts with `/`. |

The core accepts a manifest only if:
- the `id` is in the registry;
- the `id` in the manifest matches the `id` in the MQTT topic;
- `base_url` matches the registry entry.

Otherwise the core logs the reason and keeps the previous manifest.

### Menu items

- `label`: 1–40 characters. The core escapes the text.
- `path`: starts with `/`. The item link: `/c/<id><path>`.
- `key`: one letter, the access key. The core uses `o f l w n t s`. Case does not matter.
  A taken key (by the core or by a component with a lower `order`) → the item gets no key,
  and the core logs it.
- `order`: integer, default 0. Component items come after the core items: by `order`,
  then by `id`.
- Status `offline` or "unknown" → the item is grey, with the hint "unavailable".

## 4. HTTP: core paths for component `<id>`

| Core path | Component path | Access in the core |
|---|---|---|
| `GET /c/<id>` | — | 308 to `/c/<id>/` |
| `GET /c/<id>/{p}` | `GET <ui.pages>/{p}` | open, like UI pages |
| `GET /c/<id>/static/{p}` | `GET <ui.static>/{p}` | open |
| `GET /c/<id>/public/{p}` | `GET <public>/{p}` | open |
| `* /c/<id>/api/{p}` | `* /api/{p}` | like `/ops/*`: session cookie or operations token |
| `GET /c/<id>/events` | — (MQTT events) | like `/ops/*` |

Core → component:
- `Authorization: Bearer <component token>`;
- from the browser request — only `Content-Type`, `Accept`, `Range`, the method, the body, the query;
- the component does not get the user's cookies.

Component → browser (through the core):
- status and body (streamed);
- headers `Content-Type`, `Content-Encoding`, `Cache-Control`, `Content-Range`,
  `Accept-Ranges`; the core drops all other headers;
- the core adds `Content-Security-Policy: script-src 'self'` and
  `X-Content-Type-Options: nosniff`.

Core timeouts:
- connect — 5 s;
- response headers — 30 s;
- body — streamed, no overall limit.

Core errors:
- `id` not in the registry → 404;
- no manifest or status `offline` → 503 `{"error": "component <name> is unavailable"}`;
- no connection or no response → 503.

Paths the core rejects (400):
- segments `.` and `..`, also as `%2e`;
- an empty segment (`//`), except a trailing `/`;
- `/`, `\`, `;` or a control character inside a segment (after decoding);
- a page, `static` or `public` path that leads to `/api` on the component.

`/api` responses are JSON. An error is `{"error": "<text>"}` with a 4xx or 5xx code. A long
operation returns 202 with a job id; progress comes as events.

## 5. Page fragment

- The component returns a piece of HTML without `<html>`, `<head>`, `<body>`, with code 200 and
  `Content-Type: text/html`.
- The core puts the fragment into its own page: theme, header "rustmad · <name>", menu,
  `<main class="component">`.
- The core passes any other status or content type through as is.
- Styles: use the classes of the core theme (`/theme.css`). Own styles — as a file from `static`.
- Scripts — only as files: `<script src="/c/<id>/static/app.js">`. Inline scripts are
  forbidden (CSP `script-src 'self'`).
- Page requests go to `/c/<id>/api/…`. The core session cookie works: same origin.
- Events for the page: `new EventSource("/c/<id>/events")`.

## 6. MQTT

The broker is shared: other systems use it too. A component writes and reads **only
`rustmad/…` topics**.

| Topic | Body | retain | QoS |
|---|---|---|---|
| `rustmad/components/<id>/manifest` | manifest JSON (empty — remove) | yes | 1 |
| `rustmad/components/<id>/status` | `online` or `offline` | yes | 1 |
| `rustmad/<id>/events/<name>` | `{"ts": "<RFC 3339>", "data": …}` | no | 0 |

- One account, `rustmad`. The password comes from the installer.
- Size: manifest ≤ 64 KB, event ≤ 64 KB. The core drops larger ones.
- Event name: no `/`, `+`, `#` or control characters.
- Component `client_id`: `rustmad-<id>`.
- The crate's `publish_event` does not wait for the broker: with no connection and a full
  queue the event is lost (QoS 0).
- In the browser an event arrives as `event: <name>`, `data: {"ts": …, "data": …}`.
  A browser that falls behind skips old events.

### Downloads (component `fetch`)

Every download of the project goes through one queue, one task at a time
([design](superpowers/specs/2026-12-02-fetch-design.md)). A component does not download big
files itself.

| Topic | Body | retain | QoS |
|---|---|---|---|
| `rustmad/fetch/requests/<requester>` | request (below) | no | 1 |
| `rustmad/fetch/tasks/<requester>/<ref>` | task state | yes | 1 |
| `rustmad/fetch/events/progress`, `…/queue` | contract events | no | 0 |

Requests: `{"op": "download", "ref", "url", "dest", "label"?}`, `{"op": "turn", "ref",
"label", "bytes"?}`, `{"op": "progress", "ref", "done", "total"?}`, `{"op": "release",
"ref", "ok"}`, `{"op": "cancel", "ref"}`. `ref`: `[A-Za-z0-9._:-]{1,96}`, unique within the
requester; a repeated request for an active `ref` is ignored. `url`: `http`, `https`, `ftp`,
`ftps`, `sftp`, `scp`. `dest`: a relative path in the requester's storage section
`<root>/<requester>/`.

Task state: `{"ref", "state", "dest"?, "bytes"?, "reason"?, "ts"}`, `state` one of `queued`,
`running`, `turn` (the channel is yours: run your tool, send `progress`, then `release`),
`done`, `failed`, `cancelled`. Retained: after a restart, subscribe to
`rustmad/fetch/tasks/<requester>/+` to get the last state of every task. A turn is taken
back when the requester goes `offline` or sends no `progress` for 10 minutes.

### Application language

The core publishes the application language to `rustmad/config/lang` (retain, QoS 1): `ru`, `en`, `pl` or `de`. The value changes after a confirmed change of `ui.lang` (checked every 10 s). A component subscribes to the topic and shows its texts in that language; no value — `en`. In `rustmad-component`: `Presence::lang()`.

## 7. MCP

A component is an MCP server: JSON-RPC 2.0, `POST <mcp.path>`, protocol version `2024-11-05`.
The core calls it with the component token (timeout 30 s).

Methods:
- `initialize` — the `instructions` field: text for the agent;
- `tools/list` — tools with `annotations.readOnlyHint`;
- `tools/call` — result `{"content": [{"type": "text", "text": …}], "isError": false}`;
- `resources/list`, `resources/read` — text resources.

How the core shows a component to the agent:
- The tool name in the core is `<id>_<name>`, for example `hello_echo`.
- `readOnlyHint: true` → the tool is in `/mcp` (chat agent) and in `/mcp/ops`.
- No `readOnlyHint`, or `false` → the tool is only in `/mcp/ops`.
  - An agent call does not run at once. The core creates a pending action.
  - A human sees the full arguments and confirms the action in `/ui/ops`. Only then does the
    core call `tools/call`.
  - The request did not get through (no connection or a 503 response) → 503, the action stays
    in the list.
  - The request went out, but there is no answer in 30 s or the answer is a JSON-RPC error →
    502, the action is removed from the list: the component may have done the write already.
    Do not answer 503 once a write has started.
- A name equal to a core tool (for example `ops_index`) → the component tool is hidden.
- Component instructions → a section `## <name>` in the core instructions.
- A resource URI in the core is `rustmad-<id>:<uri>`, for example `rustmad-hello:saved`.
- Unknown tool: return a result with `isError: true`.
- The core refreshes the tool cache on a new manifest, on `online` and on its own start.

Rule: a tool that changes data has **no** `readOnlyHint: true`.

### ZeroClaw agent (checked 2026-11-26)

- The agent sees a new component tool in a **new chat session without a ZeroClaw restart**.
  Behaviour inside a session that is already open was not checked.
- ZeroClaw calls without a question only the tools in its `auto_approve` list (by name).
  A component tool outside the list → ZeroClaw asks for confirmation, and the core chat answers
  "assistant (zeroclaw) unavailable".
- So after a component install the operator adds its **read** tools (`<id>_<name>`) to the
  ZeroClaw `auto_approve`. Do not add write tools there: a human confirms them in `/ui/ops`.

### Trust

Component pages and scripts run on the core origin, without isolation. A component script can
do anything a core page can, including confirming actions in open mode. Register only trusted
components. Third-party components need a separate origin for components first (planned).

## 8. Token

- The component token has at least 32 characters. It is in the core registry and in the
  component config.
- The component rejects (401) every request without `Authorization: Bearer <token>`, except `health`.
- Compare the token in constant time.
- Do not write the token to logs.

## 9. Component data

Decision (2026-11-19): **no PostgreSQL.**
- A component keeps its own data — as files (JSON, FlatGeobuf, SQLite).
- User data goes into its own storage section `<storage>/<id>/`.
- Do not write into other sections. Components exchange data only through their APIs.

## 10. Contract versions

- `contract` is an integer. The core accepts version `1`.
- New fields are only added. An older core skips them.
- An incompatible change → `contract: 2`. During the transition the core accepts both versions.

## 11. Example: the `hello` component

Helpers in the `rustmad-component` crate:
- `presence::start(cfg, manifest)` — LWT, manifest, `online`, repeat on reconnect;
  `publish_event(name, data)`, `shutdown()`;
- `auth::require_token(router, token, health)` — the token layer;
- `mcp::Server` — an MCP server skeleton;
- `example` (feature `example`) — the whole `hello`.

Run it on this machine:

```sh
HELLO_TOKEN=<at least 32 characters> \
HELLO_LISTEN=127.0.0.1:9000 \
HELLO_MQTT_HOST=127.0.0.1 HELLO_MQTT_PASSWORD=<rustmad password> \
cargo run -p rustmad-component --features example --example hello
```

- Without `HELLO_MQTT_HOST` the component runs without MQTT (the core does not see it in the menu).
- `HELLO_BASE_URL` — the address for the core (default `http://<HELLO_LISTEN>`). It must
  match `base_url` in the core registry.

Check:

```sh
curl http://127.0.0.1:9000/health                       # ok
curl -H "Authorization: Bearer $HELLO_TOKEN" http://127.0.0.1:9000/ui/
```

Acceptance test of the whole contract (broker, core, `hello`):
`cargo test -p rustmad-core --test components_e2e`.

## 12. Sync kinds

Node sync ([sync.md](sync.md)) copies files between two paired nodes. A component whose
files should move with it declares a **kind**:

- **A folder.** All files of the kind live under one folder of the component's jail. The
  installer shares that folder into the sync jail (nullfs) at
  `/var/db/rustmad-sync/kinds/<folder name>`.
- **An id rule.** The id of an item is its path relative to the folder, `/` separated. An id
  has no absolute part, no `.` or `..`, no hidden part, no `\` and no control character.
  Files ending in `.part` or `.tmp` are never items. Two nodes hold the same item when the id
  and the sha256 match.
- **Append only.** Sync writes a new file under its final name and never overwrites or
  deletes one. A component must accept files that appear in its folder while it runs.
- **`sync.toml`.** The kind is one `[[kinds]]` entry:

```toml
[[kinds]]
kind = "books"                              # lower case letters, digits, -, at most 32
dir = "/var/db/rustmad-sync/kinds/library"
```

The built-in kinds have their own rules: `books` (`*.zim` at the top), `uploads` (other
files at the top), `models` (`chat/*.gguf`, `embed/*.gguf`), `maps` (`catalog.json`,
`tiles/*.pmtiles`, `pbf/*.osm.pbf`). Any other kind name takes every file under its folder.
A component that must do work after new files arrive (maps builds its road graph) offers an
API the sync service calls; it is protected by its own token, not by the component token.
