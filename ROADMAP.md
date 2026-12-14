# Roadmap

✅ done · 🚧 in progress · 📋 planned · ⏸ deferred

## Core and library

- ✅ ZIM reading (pure Rust), clean text extraction, chunking, ingestion with resume after a restart
- ✅ Hybrid search: embeddings + BM25 (Russian/English stemming), RRF
- ✅ Reader for ZIM articles, wiki pages, uploaded files and translations
- ✅ Uploads: Markdown, HTML, PDF, audio/video (ffmpeg + whisper.cpp), auto-indexing, deletion with index cleanup
- ✅ Disk index (IVF int8 + tantivy): low memory, no idle work; `migrate-index` from Qdrant with a recall gate
- ✅ Index choice at install (disk by default, or Qdrant); migration in both directions (`--from-qdrant`, `--to-qdrant`), catch-up of new points, `check-index` (recall by nprobe), automatic nprobe
- ✅ Live migration of the reference installation from Qdrant to the disk index (8.4 M points, recall@10 0.922)
- 📋 OCR for scanned PDFs and images (tesseract)

## Assistant

- ✅ Chat through ZeroClaw over MCP; sessions with memory; sources per answer
- ✅ Operations assistant: every change waits for a human confirmation
- ✅ Wiki curation from library articles; topic catalog
- ✅ Machine translation of articles, cached and searchable
- ✅ Web search (SearXNG), page summaries, import with de-duplication
- 📋 MCP tool descriptions in English; prompts per language

## Interface and languages

- ✅ Keyboard-first UI, themes, split chat/sources screen, Markdown answers
- ✅ Application language setting (`[ui] lang`): English (default), Russian; change through the assistant
- 📋 Polish and German translations (the mechanism is ready)
- ✅ Background tasks on the Status page: indexing, curation, translation, component downloads, index migration — progress bar, percent, time left (also for the assistant: `ops_jobs`)
- ✅ FreeBSD installer messages in English

## Deployment

- ✅ FreeBSD jails: Sylve API and native backends, provisioning templates, nginx with TLS
- ✅ `rustmad-install`: one installer for Docker Compose, local services and FreeBSD
- ✅ Docker Compose: core, Kiwix, Sausagewiki, ZeroClaw (images built locally; checked end to end on Linux with Rancher Desktop: upload → index → search → chat with sources)
- 📋 Docker Compose check on macOS/Windows (Docker Desktop) and on a native Linux engine
- 🚧 Local services: systemd user units, launchd agents, PowerShell scripts (unit-tested, not yet run end to end)
- ✅ CI on GitHub Actions: formatting, clippy, Linux tests, macOS and Windows builds
- 🚧 Ready OS image, FreeBSD amd64 (`img.xz`, `qcow2`, installer `iso`): offline install at the first boot, built and smoke-tested in CI (not yet run); next: arm64 (Raspberry Pi), Alpine Linux
- 📋 Prebuilt images on GHCR (amd64/arm64) and release binaries
- 📋 Transcription (whisper.cpp) in the core Docker image
- 📋 User data on separate NFS storage

## Components

- ✅ Component contract v1: menu, pages through the core, MCP tools, MQTT presence and events
- ✅ Download queue (`fetch`): every download of the project, one at a time, over MQTT (http, https, ftp, sftp, scp; resume; turns for tools with their own network use); Downloads page; installed with any component in every mode; maps use it (tile cuts take a turn, road data are queue downloads, regions can be added during a download)
- 🚧 Navigation: offline maps — component `rustmad-maps` ([design](docs/superpowers/specs/2026-11-30-maps-design.md))
  - ✅ Part 1a in code: Geofabrik region tree, size estimate, download of VersaTiles extracts with progress and ETA, Maps page (MapLibre, offline), MCP tools; install in Docker, local and FreeBSD modes
  - ✅ Part 1a: end-to-end check in Docker on Linux (Rancher Desktop) with an external MQTT broker
  - ✅ Part 1a: check on FreeBSD (jail install with Sylve: download queue, maps, routes)
  - ⏸ Part 1b: relief and satellite layers deferred — the ready sources are too heavy (elevation 331 GB, imagery 1.56 TB for the planet); a lighter source is needed first
  - ✅ Part 2a: car routes — road graph from Geofabrik PBF (chain compression, CCH), settings per road kind, route on the map, `maps_route` for the assistant; checked in the browser on Croatia
  - ✅ Part 2b step 1: blockages with detours, chokepoint report with fallback crossings (checked on Croatia: tunnels Mala Kapela, Sveti Rok)
  - ✅ Part 2b step 2: "avoid people" — zones around populated places by population, a route setting with four levels
  - ✅ "Avoid people" reworked: zones also for places without a population tag, penalty falls off from the centre and weighs by place size
  - ✅ Road graph within a memory budget: dense build (about half the memory), separate build process with a hard limit and a clear reason, a graph too big for the limit is not loaded; checked on 25 regions (9.6 GB of PBF: build 9.8 GB)
  - ✅ Part 2b step 3: print-out — route sheet and map pages with a UTM grid and MGRS corners (checked as a PDF on Zagreb–Split)
  - ✅ Part 2c: route panel — editable list of points (remove, reorder, drag), "Build" button, out-of-date mark; downloads in a "Regions" dialog; "People" layer (zones around towns); clear message for a point outside the downloaded regions
  - ✅ Part 3a: place search by name (any language, no diacritics needed); routes between place names
  - ✅ Part 3b: library articles with coordinates (geo index from ZIM) — near a point, along the route, on the map and in the print sheet; `library_near` for the assistant
  - ✅ Part 3c: navigator agent — chat switch Assistant / Navigator (Alt+N), `library_along` (route + articles on the way, `report` for chokepoints), skill `agent/skills/navigator.md` (Docker installs it). Checked live with qwen3:8b: right tool 6 of 6; the model still invents descriptions of places
  - 📋 Sea charts, dead reckoning
- 🚧 Node sync (`rustmad-sync`): a new node takes the books, index, maps, models and wiki of the home node at first boot (find by mDNS or a LAN scan, pair with a code), then both sync two-way, append only, wiki pages merged ([docs](docs/sync.md)); a smoke test of a migration in CI; not yet checked on hardware
- 📋 Radio: work with RTL-SDR receivers
- 📋 Learning (Kolibri)
