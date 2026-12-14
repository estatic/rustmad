# rustmad

**An offline knowledge library with an AI assistant.** rustmad keeps encyclopedias, books, your own documents and media on your own computer or server, makes them searchable by meaning and by words, and lets a local AI assistant answer questions with links to the sources. It works without the internet; with the internet it can also search the web and import pages.

rustmad is written in Rust, runs as a few small services, and needs no cloud account. The LLM runs locally (Ollama or any OpenAI-compatible server).

> [!WARNING]
> **Very early stage.** rustmad is tested mainly on FreeBSD (jails). Docker Compose is checked end to end on Linux (Rancher Desktop); the local-service modes and Docker on macOS and Windows are not yet tested end to end. Expect rough edges and breaking changes.
>
> **AI-generated.** The code and the documentation were generated with the help of AI.

**Goal:** an offline knowledge base you own. Planned next: navigation (offline maps) and radio — work with RTL-SDR receivers. See the [roadmap](ROADMAP.md).

## Why

- **Knowledge that stays available.** Wikipedia, Wikibooks, manuals and your notes work during an outage, in the field, on a boat, or on an isolated network.
- **Answers you can check.** The assistant cites the articles it used; one click opens the source in the built-in reader.
- **Your data, your hardware.** Files, the index and the chat stay on your machine. Nothing is sent outside unless you turn on web search.
- **Low resource use.** The disk index keeps memory use small (tens to hundreds of MB) and does no work while idle — fit for a home server or a laptop.

## What it does

| Area | Features |
|---|---|
| Library | ZIM archives (Wikipedia, Wikibooks, …) via Kiwix; upload of Markdown, HTML, PDF, audio and video (speech is transcribed with whisper.cpp). |
| Search | Hybrid search: by meaning (embeddings) and by words (BM25, Russian and English stemming), merged with RRF. Index of your choice at install: disk (IVF int8 + tantivy, low memory — the default) or Qdrant; switching later migrates the data in either direction without re-embedding, with a recall check. |
| Assistant | Chat with the library (ZeroClaw agent + MCP tools); sessions with memory; sources of each answer; an operations assistant that proposes actions — a human confirms each one. |
| Wiki | Topic pages curated by the assistant from library articles, editable by people (Sausagewiki); a catalog of topics. |
| Translation | Machine translation of articles into another language, cached and searchable. |
| Web (optional) | Web search through SearXNG, page summaries, import of pages into the library with de-duplication. |
| Maps (component) | Offline maps: pick regions in a tree, see the size, download with a progress bar; the map works without the internet. Car routes with settings (avoid motorways, ferries, tunnels, bridges, tracks, towns and villages — four levels each; towns weigh by size and roads farther from them are preferred), blockages with detours, a chokepoint report with fallback crossings. The road graph is built in a separate process within a memory limit: if it does not fit, the job says so and the rest of the system is not affected. |
| ZIM catalog | The Library tab has **+ Add books**: pick a source (Kiwix catalog with a mirror, ready-made collections, or your own OPDS catalog or folder), tick books, download them through the queue. See [docs/zim-catalog.md](docs/zim-catalog.md). |
| Mesh BBS (component) | Answers questions sent as direct messages over a Meshtastic network: a short LLM answer from the library, or the found items when the LLM is off. Your nodes (PKI, pinned keys) search the whole library; others get public sources only, or no answer. See [docs/mesh-bbs.md](docs/mesh-bbs.md). |
| Node sync | A new node (a laptop) takes the data of your home node at its first boot: books, uploads, the search index, maps, models and wiki pages — you choose which. Then the two nodes sync both ways every hour, append only (nothing is deleted); a wiki page changed on both nodes is merged. Pairing by a one-time code; signed requests over TLS. See [docs/sync.md](docs/sync.md). |
| Components | Extra services (maps, learning, …) plug in through a small contract: menu item, pages, MCP tools, events over MQTT. All downloads go through one queue (`fetch`, page Downloads), one at a time. |
| Interface | Keyboard-first, themeable (default: green terminal theme); languages: English (default), Russian (Polish and German prepared). |

## How it is built

```
browser ──► rustmad-core (Rust: UI, REST, MCP, index, ingest)
               │        │            │
               │        │            └─► Ollama / OpenAI-compatible LLM + embeddings
               │        └─► Kiwix (ZIM)    Sausagewiki (wiki)
               └─◄ ZeroClaw assistant (MCP client of the core)
```

- `crates/rustmad-core` — the core: web UI, REST API, MCP server, ingestion, disk index.
- `crates/rustmad-component` — helpers for component authors (presence, MCP, events).
- `crates/rustmad-install` — the installer for Docker Compose, local services and FreeBSD jails.
- `installer/` — FreeBSD jail installer (Sylve API or native jails).
- `deploy/` — Dockerfiles, FreeBSD provisioning templates, nginx proxy.

## Install

Short version — see **[docs/install.md](docs/install.md)** for the details and the dependency list.

```sh
git clone https://github.com/estatic/rustmad.git
cd rustmad
cargo run --release -p rustmad-install
```

The installer asks, in order: the language, the deployment mode, the install folder, the Ollama URL and models, the search index (disk or Qdrant), and optional parts (assistant, wiki). On an existing install a different index choice starts a migration of the data (`--index=disk|qdrant` without questions).

| Mode | For | Needs |
|---|---|---|
| Docker Compose | Linux, macOS, Windows (Docker Desktop) | Docker with the compose plugin, Rust to run the installer, Ollama |
| Local services | Linux (systemd user units), macOS (launchd), Windows (PowerShell scripts) | Rust, kiwix-tools, Ollama |
| FreeBSD jails | FreeBSD servers (Sylve or native jails) | FreeBSD 15, `installer/install.sh` (run from a git clone) |
| Ready OS image (FreeBSD) | a laptop, mini PC or VM: the whole system, installs offline | a USB stick or a VM — see [docs/images.md](docs/images.md) |

Then open **http://localhost:8090/**.

### A second node (node sync)

To give a laptop the data of your home node:

1. On the home node: `sh installer/install.sh add sync`, then **Settings → Sync → Allow a new node** — note the code.
2. Boot the laptop from the [OS image](docs/images.md). At the first boot, let it search the network (or give the home node's IP), choose the home node and type the code.
3. Choose what to take (all is on). The install goes on, then the migration copies the data; after that the nodes sync every hour.

On a FreeBSD host without the image, use `rustmad-sync pair` and `rustmad-sync run --first`: see [docs/sync.md](docs/sync.md#install).

Before the first start, pull the models into Ollama:

```sh
ollama pull qwen3:8b
ollama pull nomic-embed-text
```

## Use

1. **Add knowledge.** Files → upload ZIM archives (from [library.kiwix.org](https://library.kiwix.org)), PDFs, notes or recordings. With auto-indexing on, each file is indexed at once.
2. **Ask.** The home page is a chat with the assistant; answer sources appear on the right. Weak matches are folded away.
3. **Read.** Links open in the reader (Esc closes it). Library shows all books; Wiki shows curated topics.
4. **Operate.** Operations: ask the operations assistant (“index the book …”, “switch the interface to English”); it proposes an action, you confirm it. Settings and Status are next to it.
5. **Keyboard.** Menu keys: `o` Operations, `f` Files, `l` Library, `w` Wiki, `n` Settings, `t` Status, `m` Maps (with the maps component), `b` Mesh BBS (with the mesh component); `/` search; F1 help.
6. **Maps.** With the maps component: Maps → "Update catalog" → tick regions → choose the max zoom (tick "Routing" for routes) → see the size → Download. The progress bar shows the time left. Routing needs memory for the road graph, about 1.5 × the size of the regions' road data (`graph_memory_gb` in `maps.toml` sets the limit; a bigger graph can be built on a stronger machine and copied, see [docs/install.md](docs/install.md)). Then click the map to add route points; the settings re-route at once. A right click adds a blockage (red circle); "Check chokepoints" lists bridges, tunnels, ferries, borders and tolls with the way around. "Print" (scale 1:50 000 … 1:500 000) opens a printable route sheet — legs with distance, bearing and time, chokepoints, towns on the way — and map pages along the route with a UTM grid and MGRS corners.

### Example prompts

Both assistants run in ZeroClaw. Write in any language; the assistant answers in the interface language.

**Operations assistant** (Operations page, key `o`). Reads run at once; every change becomes a pending action that you confirm under "Awaiting confirmation".

| Goal | Prompt |
|---|---|
| Service status | `Are all services up?` |
| Books in the library | `Which books are in the library?` |
| Index one book | `Index the physics book.` / `Index wikipedia_en_100_mini.` |
| Re-index everything | `Re-index all books in the library.` (slow: hours on large libraries) |
| Background tasks | `What is running in the background?` |
| Job progress | `What is the status of job 7f013788-…?` |
| Curate wiki topics | `Write wiki pages for the topics: electric current, Ohm's law, capacitor.` |
| Rebuild existing topics | `Rebuild the wiki page "Ohm's law" from the library.` |
| Translate an article | `Translate the article "Nuclear reactor" into German.` |
| Interface language | `Switch the interface to English.` / `Переключи интерфейс на русский.` |
| Theme | `Switch to the terminal theme.` |
| Chat model | `Use the model qwen3:14b for answers.` |
| Auto-indexing | `Turn on auto-indexing of uploaded files.` |
| Map regions (maps component) | `Which map regions are downloaded?` / `Download maps of Monaco up to zoom 14.` |
| Route (maps component) | `Route from Zagreb to Split without motorways.` |
| Articles near a place | `What does the library say about places near Karlovac?` (uses `maps_find_place`, then `library_near`) |
| Navigator: route and places on the way | In the chat switch to **Navigator** (Alt+N): `Route from Zagreb to Karlovac — what is on the way?` (uses `library_along`) |
| Chokepoints (maps component) | `Which chokepoints are on the route from Zagreb to Split, and is there a way around?` |
| Blockage (maps component) | `The tunnel at [15.23, 45.05] is closed: add a blockage of 500 m.` (you confirm it) |

Secrets (tokens, provider addresses) are never changed through the assistant: edit `rustmad.toml` by hand.

**Chat assistant** (home page). It searches the library first and names its sources.

- `What is Ohm's law? Answer briefly.`
- `Compare a fission and a fusion reactor. Use only the library.`
- `What do my notes say about the boat engine?` (searches the wiki collection)
- `Find articles about water purification in the field.`

Documentation in Russian: [docs/ru/](docs/ru/README.md).

More: [application language](docs/i18n.md), [disk index and migration from Qdrant](docs/disk-index.md), [web import](docs/web-import.md), [component contract](docs/component-contract.md), [security and TLS](docs/security-tls.md), [search quality](docs/search-quality.md), [node sync](docs/sync.md), [FreeBSD installer](installer/README.md).

## Roadmap

See **[ROADMAP.md](ROADMAP.md)** — what is done and what is planned.

## Contributing

Fixes and additions are welcome. Open an [issue](https://github.com/estatic/rustmad/issues) for bugs, questions and ideas, or send a pull request.

## Development

```sh
cargo test --workspace          # all tests (Node is used for a few JS tests if present)
cargo clippy --workspace --all-targets -- -D warnings
sh installer/tests/run.sh       # FreeBSD installer tests (run on any POSIX shell)
```

## License

MIT — see [LICENSE](LICENSE). Sausagewiki (GPLv3), Kiwix (GPLv3), ZeroClaw and Qdrant run as separate programs; rustmad does not link them.
