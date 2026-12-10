# ZeroClaw (the rustmad AI assistant) on FreeBSD

ZeroClaw is an agent runtime (Rust). It connects to rustmad-core over MCP (http) and to an external Ollama as the LLM provider. ZeroClaw runs natively on FreeBSD (built from source; `rc.d` by hand). Source: `zeroclaw-labs/zeroclaw`, `docs/book/src/setup/freebsd.md`.

In Docker Compose and local modes `rustmad-install` builds and configures ZeroClaw itself (see [docs/install.md](../docs/install.md)); this page is for FreeBSD jails.

Russian version: [docs/ru/agent/README.md](../docs/ru/agent/README.md).

## What connects to what

- ZeroClaw → MCP `https://rustmad.home/mcp` (rustmad-core; needs `Authorization: Bearer <api_token>`).
- ZeroClaw → LLM `http://10.10.0.143:11434` (Ollama, provider `ollama.home`).
- Tools: `rustmad__library_search/get/list/ingest` (see `skills/library.md`).
- Agents: `assistant` (public chat), `navigator` (chat switch "Navigator": routes and places, read only; `skills/navigator.md`), `operator` (`/ui/ops`; `skills/ops.md`), `mesh` and `mesh_public` (the mesh BBS through `POST /mesh/ask`: short plain answers; `mesh_public` reads only public sources through MCP `/mcp/public`; `skills/mesh.md`), `reviewer` (the map's "Review with AI" button through `POST /maps/review`; no tools: it chooses one of the detour candidates that maps measured; `skills/reviewer.md`; one turn by `runtime_profiles.reviewer`).

## Steps (in a FreeBSD jail)

1. Create a jail (base 15.1) through Sylve.
2. In the jail: `pkg install -y rust git`.
3. Build: `git clone https://github.com/zeroclaw-labs/zeroclaw.git && cd zeroclaw && cargo build --release` → `target/release/zeroclaw`. Slow (large workspace).
4. Install the binary: `install -m 755 target/release/zeroclaw /usr/local/bin/zeroclaw`.
5. Service user: `pw useradd zeroclaw -m -s /usr/sbin/nologin`.
6. Config: put `zeroclaw.toml` → `~zeroclaw/.zeroclaw/config.toml`. Fill in `@@CHAT_MODEL@@` from `curl http://10.10.0.143:11434/api/tags`.
7. The MCP token (into the secrets, not the file):
   `doas -u zeroclaw zeroclaw config set mcp.servers.rustmad.headers.Authorization` → enter `Bearer <rustmad-core api_token>`.
   (The rustmad-core api_token is in the core jail: `/usr/local/etc/rustmad/rustmad.toml`, key `api_token`.)
8. `rc.d` (from `docs/book/src/setup/freebsd.md`, better `dist/freebsd/zeroclaw-hardened.rc`), `daemon --host 0.0.0.0` for LAN access. `sysrc zeroclaw_enable=YES zeroclaw_runas=zeroclaw`, `service zeroclaw start`.

9. Skills (by hand, in every mode): `zeroclaw skills bundle add ops`, `zeroclaw skills bundle add nav` `zeroclaw skills bundle add review` and `zeroclaw skills bundle add mesh`; copy `skills/ops.md` → `<ops bundle>/rustmad-ops/SKILL.md`, `skills/navigator.md` → `<nav bundle>/rustmad-navigator/SKILL.md` `skills/reviewer.md` → `<review bundle>/rustmad-reviewer/SKILL.md` and `skills/mesh.md` → `<mesh bundle>/rustmad-mesh/SKILL.md`. Without the skill the navigator works from the tool descriptions only.

## Check

- `zeroclaw --version`; `service zeroclaw status`.
- Gateway: `fetch -qo - http://127.0.0.1:42617/health` → `"status":"ok"`.
- Tools: in the logs or config, the `assistant` agent loads the `library` bundle.
- End to end: ask a question about an indexed book → an answer with a source link.

## Notes

- If rustmad-core has a token, `Authorization` is required; otherwise MCP returns 401/403. The token lives in the ZeroClaw secrets (encrypted).
- The provider and model are replaceable: instead of Ollama use llama.cpp, LM Studio, DeepSeek (OpenAI-compatible) or a local `llm` jail.
- "assistant (zeroclaw) unavailable" in the chat usually means ZeroClaw cannot reach the LLM provider: check that Ollama is running and listens on the LAN.
