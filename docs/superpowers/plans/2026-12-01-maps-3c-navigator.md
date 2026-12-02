# Maps 3c — navigator agent — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans.

**Goal:** A separate ZeroClaw agent `navigator` answers route and place questions with short tool answers that a 7–8B model on CPU can use: "route from A to B, what is on the way", "what is near X". The chat has an "Assistant / Navigator" switch.
**Spec:** maps design §8 part 3 (approved split 3a/3b/3c, 2026-12-01). User decision 2026-12-01: a new agent `navigator`; the agent `assistant` does not change.

Rulings (Claude's call):
- Tool answers of the maps component are already one line per item; no change for the model.
- "What is on the way" needs the route line, and the model must not see it. New core MCP tool `library_along {points, settings?, radius_km?, limit?}`: the core calls the component tool `maps_route` with a hidden flag `geometry: true` (not in the schema), gets JSON `{summary, geometry}`, thins the line, runs `GeoIndex::along`, answers in text: the route summary + up to `limit` (default 10, max 30) lines `<at_km> km — <title> (<dist> km off the road)`. No maps component or no routing layer → a clear error text.
- `/chat` takes `agent: "assistant" | "navigator"` (default assistant; other values → 400). Navigator sessions go to ZeroClaw as `nav-<session>`; a public session id with the `nav-` prefix is reserved (like `ops-`). Navigator questions get no web search and no library sources list (the sources are about articles, not places).
- Config `zeroclaw_nav_agent` (default `navigator`, env `RUSTMAD_ZEROCLAW_NAV_AGENT`).
- Navigator tools (read only, auto-approved): every read tool of `/mcp` except `maps_route`; routes only through `library_along` (with `report` for chokepoints) — live check: qwen3:8b picked maps_route or library_search instead.

### Task 1: maps `route` geometry flag
`maps_route` with `geometry: true` returns JSON text `{"summary": "<line>", "geometry": [[lon, lat], …]}`; without the flag the answer is unchanged; the flag is not in the tool schema.
Tests: flag on → JSON with geometry and summary; flag off → the same line as before; schema has no `geometry`.

### Task 2: core MCP `library_along`
In `/mcp` (read; the operator gets it through the library bundle). Calls `maps_route` through the component gateway, thins the line (≤ 5 000 points), `along(radius, limit)`, short text answer.
Tests (mock component): answer lists articles in route order with km; no maps component → error text; component error passes through; listing has the tool; bad `radius_km`/`limit` clamped.

### Task 3: `/chat` navigator mode
`ChatBody.agent`; `AppState.nav_chat`; session prefix `nav-`; no web search, no sources for the navigator.
Tests: navigator request reaches agent `navigator` with session `nav-…`; unknown agent → 400; public `nav-` session → 400; assistant unchanged; navigator not configured → 503.

### Task 4: chat UI switch
`static/chat.js`: switch "Assistant / Navigator" above the input (keyboard: `Alt+N`), the mode is kept per session, sent as `agent`. Texts through i18n (en, ru).
Tests: `node --test` for the request body; i18n keys present.

### Task 5: agent config and skill
`agent/zeroclaw.toml`: `[agents.navigator]`, `[risk_profiles.navigator]`; `agent/skills/navigator.md`: steps (find places → route / along / near), answer form (distance, time, chokepoints, up to 5 places), no invented places, reply language. Installer/provision: install the skill like `ops` (if the installer manages ZeroClaw skills). Docs: README example prompts, ROADMAP 3c, `docs/component-contract.md` if the gateway use is new.

### Task 6: live check
On a test setup with `qwen3:8b`: 5–6 questions (route Zagreb → Karlovac with places on the way; what is near Karlovac; route with a blockage; unknown place; route without routing layer). Record answer time and invented facts. Needs a decision of the user on where to run it (the maps set is not deployed).
