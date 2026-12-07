# Spike: switching ZeroClaw agents' LLM provider from core (2026-12-05)

ZeroClaw 0.9.0, gateway with pairing; core uses its paired token (`zeroclaw_token`).

## Findings

- `GET /api/config/status`, `GET /api/config/reload-status`, `GET /api/config` → 200 with
  the paired bearer token from the core host. They are not loopback-only (unlike the admin
  pair-code endpoints).
- `PATCH /api/config` with `Content-Type: application/json-patch+json` and
  `[{"op":"test","path":"/agents/operator/model_provider","value":"<old>"},
    {"op":"replace","path":"/agents/operator/model_provider","value":"<new>"}]`
  → 200 `{"saved": true, "results": [...], "warnings": [...]}`; `config.toml` is rewritten.
- JSON Pointer of an agent's provider: `/agents/<alias>/model_provider`.
- `reload-status` then shows `pending_reload: true`, record target `daemon`, outcome
  `queued_for_reload`, and stays so. The change still applies at once to new chat
  sessions: `operator` switched to a provider whose model is missing → the next
  `/ops/chat` failed (502); switched back → the next `/ops/chat` answered with the
  llama.cpp model (200). No restart.
- The `test` op makes the patch safe against a concurrent change (409/4xx if the current
  value differs).

## Decision

**A** — core switches ZeroClaw over HTTP: one `test` + `replace` pair per agent in one
PATCH, then reads `GET /api/config` back to confirm the values. Do not wait for
`pending_reload` to clear (it does not); confirm by the read-back. No helper in the
ZeroClaw jail.
