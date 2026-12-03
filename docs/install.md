# Installing rustmad

rustmad has three deployment modes. The installer (`rustmad-install`) asks which one to use; every answer also has a flag.

```sh
cargo run --release -p rustmad-install -- [flags]
```

| Flag | Meaning |
|---|---|
| `--lang=ru\|en\|pl\|de` | Application language (the first question). pl/de show English texts for now. |
| `--mode=docker\|local\|freebsd` | Deployment mode. |
| `--dir=PATH` | Install folder (default `~/rustmad`). Holds `rustmad.toml`, data and service files. |
| `--provider-url=URL` | Ollama or another OpenAI-compatible server (default `http://localhost:11434`; in Docker `http://host.docker.internal:11434`). |
| `--chat-model=M`, `--embed-model=M` | Defaults `qwen3:8b`, `nomic-embed-text`. |
| `--no-assistant`, `--no-wiki` | Leave out ZeroClaw or Sausagewiki. |
| `--index=disk\|qdrant` | Search index (default `disk`): disk — low memory, slower search; Qdrant — fast, several GB of RAM. Docker adds a `qdrant` service; local mode needs `--qdrant-url`. On an existing install a change prints the migration commands and keeps the current index until the migration passes ([disk-index.md](disk-index.md)). |
| `--qdrant-url=URL` | Qdrant for local mode with `--index=qdrant` (the installer does not install Qdrant locally). |
| `--repo=PATH` | The rustmad source folder (default: the one the installer was built from). |
| `--yes` | No questions: flags plus defaults; commands run without asking. |

Re-running the installer keeps the tokens in `rustmad.toml`.

## Common dependencies

| Dependency | Why | How |
|---|---|---|
| Rust (stable) | builds the installer and, in local mode, the services | <https://rustup.rs> |
| Ollama | LLM for answers, embeddings for search | <https://ollama.com>, then `ollama pull qwen3:8b` and `ollama pull nomic-embed-text` |
| Git | fetches the source | system package |

Any OpenAI-compatible server (llama.cpp server, LM Studio, a hosted API) works instead of Ollama: give its URL with `--provider-url`. The embedding model must stay the same after indexing (its vector size is fixed in the index).

## Mode 1 — Docker Compose (Linux, macOS, Windows)

Needs: Docker Engine or Docker Desktop **with the compose plugin** (`docker compose version` must work).

The installer writes into the install folder:

- `rustmad.toml` — core config (mode 600), the chosen index, chosen language;
- `compose.yaml` — services `core`, `kiwix`, and optionally `wiki`, `assistant`; images are built from this repository;
- `.env` — tokens for the assistant (mode 600; not in `compose.yaml`).

Then it builds the images one by one (`docker compose build <service>`) and runs `docker compose up -d` (each after a yes). The first build takes a while (Rust builds of the core, Sausagewiki and ZeroClaw); give the Docker VM (Docker Desktop, Rancher Desktop) at least 6 GB of memory.

Docker Desktop and Rancher Desktop share only some host folders with their VM (by default your home folder). Keep the install folder there (the default `~/rustmad` is fine): for a folder outside, Docker silently mounts an empty directory instead of `rustmad.toml`, and the core does not start.

Reaching Ollama on the host: containers use `http://host.docker.internal:11434`.
- Docker Desktop and Rancher Desktop provide this name themselves; the installer detects them (`docker info`) and leaves it alone.
- A native engine (Docker Engine on Linux) gets `host.docker.internal:host-gateway` in `compose.yaml`. Ollama must then listen on more than `127.0.0.1`: set `OLLAMA_HOST=0.0.0.0:11434` for the Ollama service (for example `systemctl edit ollama`), and keep port 11434 closed to the outside with your firewall.

Ports are published on `127.0.0.1` only: core `8090`, Kiwix `8080`, wiki `8081`. The assistant gateway stays inside the compose network.

Manage: `docker compose ps`, `docker compose logs -f core`, `docker compose down` (data stays in volumes), after `git pull`: `docker compose build core` (and `wiki`, `assistant` if their versions changed), then `docker compose up -d`.

Known limits: audio/video transcription is not in the core image yet (no `whisper-cli`); uploads of audio/video stay unindexed.

## Mode 2 — local services (no Docker)

Needs, in addition to the common dependencies:

| OS | Kiwix (`kiwix-serve`, `kiwix-manage`) | Service manager |
|---|---|---|
| Linux | package `kiwix-tools` (apt, dnf, pacman, …) | `systemd --user` |
| macOS | `brew install kiwix-tools` | launchd (user agents) |
| Windows | zip from <https://download.kiwix.org/release/kiwix-tools/>, add to `PATH` | PowerShell scripts |

Optional: `ffmpeg` and `whisper-cli` (whisper.cpp) for audio/video transcription.

What the installer does (each command after a yes):

1. Writes `rustmad.toml` (the chosen index, `http://localhost` addresses) and the `data/` folders.
2. Builds the core: `cargo build --release -p rustmad-core`.
3. Installs Sausagewiki and ZeroClaw at pinned revisions: `cargo install --git … --rev … --root <dir>` (binaries in `<dir>/bin`).
4. Writes the ZeroClaw config `<dir>/assistant/.zeroclaw/config.toml` (MCP tokens in headers; gateway on `127.0.0.1` only).
5. Writes service files and starts them:
   - Linux: `~/.config/systemd/user/rustmad-*.service`, then `systemctl --user enable --now …`. To keep them running after logout: `loginctl enable-linger $USER`.
   - macOS: `~/Library/LaunchAgents/org.rustmad.*.plist`, then `launchctl load -w …`; logs in `<dir>/logs`.
   - Windows: `<dir>\start-rustmad.ps1` and `stop-rustmad.ps1`. Start: `powershell -ExecutionPolicy Bypass -File <dir>\start-rustmad.ps1`. For start at logon add the script to Task Scheduler.

Addresses: core `http://localhost:8090`, Kiwix `:8080`, wiki `:8081`, assistant gateway `:42617` (all on `127.0.0.1`).

Known limits: on Windows, Kiwix does not pick up new ZIM files by itself — after an upload run `kiwix-manage <dir>\data\kiwix\library.xml add <file.zim>`. Windows and macOS builds are not covered by CI yet.

## Mode 3 — FreeBSD jails

For FreeBSD 15 servers with Sylve or native jails. The installer runs `installer/install.sh --lang=<lang>`; see [installer/README.md](../installer/README.md) for the services (Qdrant or disk index, Kiwix, Sausagewiki, core, nginx proxy with TLS, ZeroClaw) and the flags.

## After the install

- Open `http://localhost:8090/` (FreeBSD: `https://rustmad.home/` behind nginx).
- Upload a ZIM archive in Files. Small ones to start: `wikipedia_en_100_mini`, or a Wikibooks archive.
- Change the language later in Settings, or ask the operations assistant.
- The tokens are in `rustmad.toml` (`api_token` for the API and MCP, `ops_token` for operations, `agent_ops_token` for the assistant). Keep this file private.
