# Fetch 2 — install `rustmad-fetch` in every mode — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every install with a component also gets the `fetch` service (Docker, local, FreeBSD jails), registered in the core, sharing storage with the components.

**Architecture:** `fetch` is implied by any component (it is not a user choice). Its storage root is the install's data folder: Docker bind mount `./data`, local `<dir>/data`, FreeBSD a read-write nullfs of each component's data folder into the fetch jail.

**Tech Stack:** Rust (`rustmad-install`), POSIX sh (`installer/`), Docker Compose, FreeBSD rc.d.

**Spec:** `docs/superpowers/specs/2026-12-02-fetch-design.md` §7.7 (and §7.2 storage).

## Global Constraints

- Port 8097; registry id `fetch`; config `fetch.toml` mode 600 (FreeBSD 640 root:rustmad + `token_file` 600 rustmad).
- `fetch` is added whenever `components` is not empty; it is never listed in `COMPONENTS` (not a user choice).
- Storage root: Docker `/var/db/rustmad-fetch/data` = bind `./data`; local `<dir>/data`; FreeBSD `/var/db/rustmad-fetch/data/<component>` = nullfs **rw** of the component's data folder. State: Docker named volume `fetch-state` at `/var/db/rustmad-fetch`; local `<dir>/data/.fetch`; FreeBSD `/var/db/rustmad-fetch`.
- FreeBSD: the `rustmad` user has the **same uid** in the fetch jail and in each component jail it writes into (files stay usable by the component). New jails use uid **8090** (**Claude's call**); an existing maps jail keeps its uid and the fetch jail takes it.
- curl check (local, FreeBSD): `curl -V` must list `sftp` and `scp`; missing → warning, not refusal.
- Secrets only in files of mode 600 / `.env`; never in argv or output (installer rule).
- Tests: `cargo test -p rustmad-install`; `sh installer/tests/run.sh` (shell tests); clippy clean. Branch `maps-3`, no push.

## Review Focus

- Rerun of the installer keeps the fetch token (registry) and the queue state (Docker volume / data folder) (Task 1 and Task 2 tests).
- FreeBSD reboot: the rw share comes back before the jails start (Task 4: `rustmad-shares.sh` honours `rw`).
- A link swapped into the share path inside a jail → no mount (existing realpath check also for rw; Task 4 test).
- Old shares journal lines (ro) keep working (Task 4 test).
- Uninstall of maps removes the fetch share of maps (Task 4: `unshare_library` covers the new line).

---

### Task 1: Answers, registry and `fetch.toml`

**Files:** Modify `crates/rustmad-install/src/{components.rs, main.rs}`; Test `crates/rustmad-install/tests/components.rs`.

**Interfaces — Produces:**
- `pub const FETCH_PORT: u16 = 8097;`
- `pub fn fetch_base_url(a: &Answers) -> String` (Docker `http://fetch:8097`, else `http://127.0.0.1:8097`).
- `pub fn needs_fetch(a: &Answers) -> bool` (`!a.components.is_empty()`).
- `render_registry` adds `[[component]] id = "fetch"` when `needs_fetch`, token kept from the previous file.
- `pub fn fetch_token(registry: &str) -> Option<String>`.
- `pub fn render_fetch_toml(a: &Answers, token: &str, mqtt_password: &str) -> String` — `listen`, `base_url`, `token`, `root`, `state_dir`, `curl`, `[mqtt]` (same broker host rule as maps).
- `write_config` writes `fetch.toml` (600) when `needs_fetch`.

- [ ] **Step 1:** Tests `registry_has_fetch_with_any_component` (maps → both entries; no components → neither), `fetch_token_kept_on_rerun`, `fetch_toml_for_docker_and_local` (Docker: `listen = "0.0.0.0:8097"`, `root = "/var/db/rustmad-fetch/data"`, `state_dir = "/var/db/rustmad-fetch"`, mqtt host `host.docker.internal` for a localhost broker; local: `127.0.0.1:8097`, `root = "<dir>/data"`, `state_dir = "<dir>/data/.fetch"`, `curl = "curl"`).
- [ ] **Steps 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(install): fetch registry entry and fetch.toml with any component`.

### Task 2: Docker

**Files:** Create `deploy/docker/fetch.Dockerfile`; Modify `crates/rustmad-install/src/compose.rs`; Test `crates/rustmad-install/tests/{compose.rs, docker_files.rs}`.

**Interfaces:** `build_services` puts `fetch` right after `core` when `needs_fetch`. Compose service:

```yaml
  fetch:
    build: {context: <repo>, dockerfile: deploy/docker/fetch.Dockerfile}
    restart: unless-stopped
    volumes:
      - ./fetch.toml:/usr/local/etc/rustmad/fetch.toml:ro
      - ./data:/var/db/rustmad-fetch/data
      - fetch-state:/var/db/rustmad-fetch
    <extra_hosts as for maps>
```

plus `fetch-state:` under `volumes:`. No published port. Dockerfile: `rust:1-bookworm` build `-p rustmad-fetch`; runtime `debian:bookworm-slim` with `ca-certificates curl openssh-client`; `CMD ["rustmad-fetch", "/usr/local/etc/rustmad/fetch.toml"]`; `EXPOSE 8097`.

- [ ] **Step 1:** Tests `compose_has_fetch_with_maps` (service, bind `./data:/var/db/rustmad-fetch/data`, `fetch-state` volume, no `ports` in the fetch block, `fetch` before `maps` in `build_services`), `compose_without_components_has_no_fetch`, `fetch_dockerfile_has_curl_and_binary` (file contains `curl`, `-p rustmad-fetch`, `rustmad-fetch /usr/local/etc/rustmad/fetch.toml`).
- [ ] **Steps 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(install): fetch service in Docker Compose`.

### Task 3: Local mode

**Files:** Modify `crates/rustmad-install/src/{local.rs, main.rs}`; Test `crates/rustmad-install/tests/local.rs`.

**Interfaces:** `local::specs` adds `Spec { name: "fetch", program: <repo>/target/release/rustmad-fetch[.exe], args: [<dir>/fetch.toml], env: [] }` before `maps`; `main.rs` local path builds `-p rustmad-fetch` and creates `<dir>/data/.fetch`; `pub fn curl_has_ssh(curl_v: &str) -> bool` (the `Protocols:` line has `sftp` and `scp`); the installer runs `curl -V` and prints a warning line when it is false or curl is missing.

- [ ] **Step 1:** Tests `local_specs_include_fetch_before_maps`, `curl_ssh_check` (a `Protocols: http https sftp scp` line → true; without `scp` → false; empty → false).
- [ ] **Steps 2–4:** FAIL → implement → PASS.
- [ ] **Step 5:** Commit `feat(install): fetch service in local mode; curl ssh check`.

### Task 4: FreeBSD jails

**Files:** Create `deploy/rustmad-fetch/freebsd/{provision.sh, rc.d/rustmad_fetch, README.md}`; Modify `installer/install.sh` (`install_fetch`, call from the components path before `install_maps`, `share_rw`, `unshare_library` covers rw lines), `deploy/host/rustmad-shares.sh` (field 6 options: `rw…` → `mount -t nullfs -o rw`, else `ro`), `deploy/rustmad-maps/freebsd/provision.sh` (`RUSTMAD_UID` → `pw useradd -u`), `deploy/provision-lib.sh` (`user_add` takes an optional uid: `user_add <name> <home> <shell> [-m] [uid]` — keep the call order compatible); Test `installer/tests/{test-shares.sh, test-templates.sh, test-install.sh}`.

**Interfaces:**
- Template env: `FETCH_TOML` (ready file), `RUSTMAD_UID`. Provision: `pkg_add rust curl`; user `rustmad` with `RUSTMAD_UID`; build `-p rustmad-fetch`; install binary; dirs `/var/db/rustmad-fetch/data` (rustmad 750); config 640 root:rustmad; rc.d; `curl -V` check → log a warning; enable, not start.
- `install_fetch`: own environment (`svc_env fetch`), uid = `id -u rustmad` in the maps jail when it exists, else 8090; `fetch.toml` with `token_file = "/usr/local/etc/rustmad/fetch.token"`, `root = "/var/db/rustmad-fetch/data"`, `[mqtt]`; `component_register fetch "http://<addr>:8097"`; start.
- `share_rw <component env> <fetch env> <component data dir>`: source `<component root><data dir>`, destination `<fetch root>/var/db/rustmad-fetch/data/<component>` (created), journal line `"<comp> <fetch> <src> <dst> nullfs rw,late 0 0"`, same realpath checks as `share_library`; `install_maps` calls it with `/var/db/rustmad-maps` after both exist, and passes `RUSTMAD_UID` (fetch's uid) to a new maps jail.

- [ ] **Step 1:** Shell tests: `rustmad-shares.sh` mounts `-o rw` for a `rw,late` line and `-o ro` for an old line; a link in the rw path → no mount; `unshare_library` removes the rw line of the env; the fetch template passes `sh -n` and shellcheck (as other templates in `test-templates.sh`); `install.sh` with maps calls `install_fetch` before `install_maps` (fake backend in `test-install.sh`).
- [ ] **Steps 2–4:** FAIL → implement → PASS (`sh installer/tests/run.sh`).
- [ ] **Step 5:** Commit `feat(install): fetch jail on FreeBSD with rw storage shares and one uid`.

### Task 5: Docs and live check in Docker

**Files:** Modify `README.md` (install section: the Downloads service comes with any component), `docs/ru/…` copy if the README section has one, `agent/zeroclaw.toml` (`rustmad__fetch_queue` in `auto_approve`/`allowed_tools` of `assistant`, `navigator` and the ops profile), `ROADMAP.md` (Components: "✅ Download queue (fetch)").

- [ ] **Step 1:** In `~/rustmad-navtest` rerun `rustmad-install --mode=docker` with the same answers; `docker compose up -d --build`; check: `fetch` container up, `rustmad/components/fetch/status = online` (mosquitto_sub), the Downloads menu item in the core page, and an end-to-end request with `mosquitto_pub` to `rustmad/fetch/requests/maps` for a small file → retained `done`, file under `data/maps/`.
- [ ] **Step 2:** Workspace tests, clippy, shell tests; commit `docs: download queue install; roadmap`.
