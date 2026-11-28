# Security: TLS, public UI, operations without tokens

The security decisions of the reference FreeBSD installation and the risks that remain.

Russian version: [docs/ru/security-tls.md](ru/security-tls.md).

## Finding: tokens in clear text (2026-11-16, closed 2026-11-18)

ZeroClaw called the core MCP at `http://10.10.0.138:8090/mcp` with `Authorization: Bearer <api_token>` **in clear text**. On the LAN the token could be captured (cleartext-credential-transport, MEDIUM). A long-lived API token in clear text is worse than http without a token: capturing it gives MCP access.

Acceptance:
- The token does not cross the network unencrypted.
- `agent/zeroclaw.toml` uses `https://` URLs.

### What was done (`deploy/proxy/freebsd/`)

- nginx with TLS in the rustmad jail: `rustmad.home`, `kiwix.home`, `wiki.home`. Self-signed certificate, SAN for the three names.
- ZeroClaw calls `/mcp` and `/mcp/ops` only through `https://rustmad.home` (`agent/zeroclaw.toml`). The certificate is trusted in the ZeroClaw jail (`certctl`). Checked: the nginx log shows `POST /mcp` from the ZeroClaw jail; the chat answers with sources.
- http → https (301). https by IP or by an unknown name — the connection is closed (`ssl_reject_handshake`).
- Rate limit per IP: 10 requests/s, burst 60 → 429 (remaining risk: embedding calls).

Both acceptance points are met for ZeroClaw, the only permanent client with a token.

Remaining (not blocking):
- Ports `8090` (core), `8080` (Kiwix, Sausagewiki) on the LAN in clear text — close them with `listen = "127.0.0.1:8090"` and a proxy on loopback; for Kiwix and the wiki — pf or binding to the proxy address.
- Ollama `http://10.10.0.143:11434` has no TLS, but also no credentials (no API key). Capturing gives only request texts.
- mTLS between jails and a UI login — not done: the UI is public by decision (below).

In Docker Compose and local modes all ports are published on `127.0.0.1` only, and traffic stays on the host.

## Public UI vs protected search (2026-11-16)

**Finding (HIGH):** the public `GET /?q=...` runs a search on the server, so an unauthenticated client (within the host guard) can search the library, while the `/search` API needs a token.

**Decision:** the user's explicit requirement: "the UI must open without authorization by default; the token is for the other services". rustmad is a public offline library for the LAN. Search content is **public reference material** (Wikipedia and the like), not private data. Writing and agent endpoints stay behind tokens: `/search` (API), `/mcp`, `/ingest`, writes to `/wiki`. The DNS rebinding guard (host check by `allowed_hosts`) limits reach. So public search through the UI is **intentional**. Confirmed by the user on 2026-11-16.

**Remaining risk:** embedding provider calls on anonymous requests (abuse/DoS) — limited by the nginx rate limit.

Possible hardening: a UI login (session instead of Bearer); a "closed mode" with the whole UI behind a session.

## Wiki and uploads (2026-11-18)

- `https://wiki.home` opens Sausagewiki directly: page edits there need **no authorization** (that is how Sausagewiki works). Writes through rustmad (`/wiki/*`) need the API token. Decision: the wiki stays editable by people on the LAN. To close writes: pf or `limit_except GET HEAD` in `wiki.home`.
- File upload (`/ops/upload`) needs the human operations access; the agent token does not open it. Documents are readable publicly (`/reader/file`) only after indexing, like the rest of the library.

## UI operations without tokens (2026-11-18)

User requirement: "the user must not enter any tokens; they must simply upload files".

- `[ui] open_ops = true` (default): `/ops/*` (upload, files, settings, confirming agent actions, operator chat) — without a token for everyone on the LAN.
- Kept: requests from a foreign Origin are rejected (CSRF), the `Host` check (DNS rebinding), the nginx rate limit, the upload size limit.
- The agent MCP (`/mcp/ops`) always needs `agent_ops_token`: the agent only proposes actions; a human confirms them in the UI.
- A human differs from the agent by a hidden UI session cookie (`rustmad_ui`, HttpOnly, SameSite=Strict): a rustmad page sets it on open. Without it (agent over MCP, curl, a foreign site) `/ops/*` gives 401. The value is derived from `ops_token` (survives a restart; the token cannot be recovered from it). A script can also send `Authorization: Bearer <ops_token>`. So the agent cannot confirm its own proposal.
- Remaining risk: a program on the LAN that opens a rustmad page itself gets the cookie. This is the "anyone on the LAN" level the user chose.
- Risk: anyone on the LAN can upload files, change settings and confirm actions. To close it: `open_ops = false` (the UI asks for the operations token again).
