# Deploy on Linux, macOS and Windows — design

Date: 2026-11-28. Branch: `i18n` (continues it; one PR for language + install).

## Goal

The installer asks how to deploy, then sets rustmad up:

1. **Docker Compose** (Linux, macOS, Windows with Docker Desktop).
2. **Local services** (no Docker): processes on this computer, addresses `http://localhost:<port>`.
3. **FreeBSD jails** (Sylve / native) — the existing `installer/install.sh`, unchanged.

User decisions (2026-11-28): one Rust installer binary; local mode without nginx/TLS and with the disk index (no Qdrant); Docker images built locally (`build:`), GHCR later; Ollama stays external.

## Installer: `crates/rustmad-install`

- One binary, `rustmad-install`. Plain terminal prompts (numbered choices), no TUI crate: works the same in any terminal on any OS.
- Questions, in order: language (`ru`/`en`/`pl`/`de`) → mode (docker / local / freebsd) → install folder → Ollama URL → chat model → embedding model → options (assistant ZeroClaw on/off, wiki on/off).
- Flags for every answer (`--lang`, `--mode`, `--dir`, `--provider-url`, `--chat-model`, `--embed-model`, `--no-assistant`, `--no-wiki`, `--yes`).
- Texts: its own catalogs `crates/rustmad-install/locales/{ru,en}.toml` (same rules as the core; pl/de → en).
- Output in the install folder:
  - `rustmad.toml` — tokens generated once and kept on re-run; `[ui] lang`; `[index] backend = "disk"`.
  - docker: `compose.yaml` + `.env` (tokens for services); then `docker compose up -d --build` (asks first).
  - local: service definitions for the OS (below) and a `README-local.txt` with start/stop commands.
  - freebsd: runs `installer/install.sh --lang=<lang>` from the repository.
- Pure functions render every file; unit tests cover them. The binary only asks, writes and runs commands.

## Docker Compose

| Service | Image | Port on the host |
|---|---|---|
| `core` | `deploy/docker/core.Dockerfile` (multi-stage Rust build, Debian slim runtime with `ffmpeg`, `whisper-cli` optional) | `127.0.0.1:8090` |
| `kiwix` | `ghcr.io/kiwix/kiwix-tools` + `deploy/docker/kiwix-entrypoint.sh` (adds new ZIM files with `kiwix-manage`, `kiwix-serve --monitorLibrary`) | `127.0.0.1:8080` |
| `wiki` | `deploy/docker/sausagewiki.Dockerfile` (pinned rev, as in FreeBSD) | `127.0.0.1:8081` |
| `assistant` | `deploy/docker/zeroclaw.Dockerfile` (ZeroClaw 0.9.0, rev `6e83982`) + entrypoint that writes `config.toml` from `agent/zeroclaw.toml` | not published |

- Volumes: `library` (core rw, kiwix ro), `core-data` (`/var/db/rustmad`: index, files.json, curated), `wiki-data`, `assistant-data`.
- Inside the compose network the services use names (`http://kiwix:8080`); ZeroClaw reaches MCP at `http://core:8090/mcp` with the token in a header (network is private; no TLS). Gateway pairing is off; the gateway is not published to the host.
- Ollama: `PROVIDER_URL`, default `http://host.docker.internal:11434` (`extra_hosts: host-gateway` on Linux).

## Local services

- Index: disk (`[index] backend = "disk"`). No Qdrant, no nginx.
- Binaries: `rustmad-core` from this repository (`cargo build --release`); Sausagewiki and ZeroClaw with `cargo install --git … --rev …` (pinned revs); `kiwix-serve` from the OS package or kiwix.org download — the installer checks `PATH` and prints the command for the OS.
- Service definitions:
  - Linux: `systemd --user` units in `~/.config/systemd/user/rustmad-*.service`.
  - macOS: launchd agents in `~/Library/LaunchAgents/org.rustmad.*.plist`.
  - Windows: `start-rustmad.ps1` / `stop-rustmad.ps1` and an optional Task Scheduler entry at logon (`schtasks`).
- Addresses in `rustmad.toml`: `http://localhost:8080` (kiwix), `http://localhost:8081` (wiki), `http://localhost:42617` (assistant); core on `127.0.0.1:8090`, `allowed_hosts = ["localhost", "127.0.0.1"]`.

## Tests

- Config render: tokens kept on re-run; lang; disk index; local addresses vs compose names.
- Compose render: only selected services; host ports bound to `127.0.0.1`; no secrets in `compose.yaml` (they go to `.env`).
- Unit renders: systemd unit, launchd plist (valid XML), PowerShell scripts contain each service.
- Argument parsing; `--yes` uses defaults; bad `--lang` / `--mode` → error.
- Smoke: `docker build -f deploy/docker/core.Dockerfile .` locally (manual, logged in the ledger).

## Not in scope now

- Image publishing (GHCR), signed Windows/macOS binaries, GPU Ollama in compose, Qdrant in compose (the disk index replaces it; Qdrant stays possible by editing `[index]`).
