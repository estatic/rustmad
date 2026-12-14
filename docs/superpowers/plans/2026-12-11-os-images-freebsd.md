# OS images (FreeBSD amd64) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** FreeBSD 15 amd64 images (`.iso` installer, `.img.xz` for USB/disk/VM, `.qcow2`) with every component (core, Kiwix, wiki, fetch, maps, mesh, MQTT, llama.cpp, ZeroClaw assistant), whose first boot runs `installer/install.sh` fully offline, built and smoke-tested on GitHub Actions and attached to the release.

**Architecture:** `install.sh` and the service templates learn three local sources (base system, pkg repository, prebuilt binaries), a bundled MQTT broker and a llama.cpp LLM server. The image is the official FreeBSD ZFS VM image plus the distribution in `/usr/local/share/rustmad/`, an internal jail network (bridge + dnsmasq + pf) and a first-boot rc script that runs the installer (dialogs, or an answers file on the EFI partition). A GitHub workflow builds it in a FreeBSD VM, boots it in QEMU with an answers file and no network, checks it, and uploads it.

**Tech Stack:** POSIX sh (installer, templates, build scripts), FreeBSD 15 (jails, ZFS, pkg, pf, dnsmasq, bsddialog), Rust (core: one small change), QEMU, GitHub Actions (`vmactions/freebsd-vm`).

**Spec:** `docs/superpowers/specs/2026-12-10-os-images-design.md` (section "FreeBSD image").

**Out of this plan:** arm64 and the Raspberry Pi image (next plan).

**Branch:** `images-freebsd`, a new git worktree cut from `zim-catalog` (newest code).

## Global Constraints

- FreeBSD 15.0-RELEASE, amd64; ZFS root.
- No network during the install or after it: nothing fetched, nothing compiled on the device.
- Without the new variables (`RUSTMAD_BASE_TXZ`, `RUSTMAD_PKG_REPO`, `RUSTMAD_PREBUILT_DIR`) the installer behaves exactly as today (existing tests unchanged and green).
- Secrets are made by the installer on the device; the image holds none (test in Task 11).
- Every release file ≤ 2 GiB.
- Internal jail network `10.77.0.0/24`, host `10.77.0.1`, interface `bridge1`.
- Shell: POSIX sh, shellcheck clean; tests in `installer/tests/` style (fakes in `$TMP`), run by `sh installer/tests/run.sh`; image tests in `images/tests/`.
- Rust: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` (no pipe after clippy).
- Never create jails on the user's FreeBSD host; jails run only in a FreeBSD VM (CI or QEMU).
- English default; locale keys en+ru for every new UI string.

## Review Focus

1. Install interrupted (power cut mid-way): the next boot shows the log and offers a re-run; a re-run reuses or replaces the half-made jails without a "already exists" dead end (Task 9 test).
2. A machine with a LAN and DHCP: jails still use the internal bridge, the host keeps its LAN address, `https://<LAN IP>/` reaches the proxy (Task 8 test of pf `rdr` on every interface).
3. No display (VM): the kiosk does not start and does not block the boot (Task 12 test).
4. A package a template needs is missing from the local repository: the install stops with the package name, not a pkg network timeout (Task 2 test).
5. The answers file is malformed or names an unknown component: the installer stops before any jail is created, the message names the line (Task 9 test).

---

### Task 1: Local base system for jails

**Files:** Modify `installer/lib/backend/jail.sh`; Test `installer/tests/test-jail.sh`

**Interfaces:** Produces: `RUSTMAD_BASE_TXZ=<file>` → `backend_create` unpacks that file and never calls `fetch`; a missing or empty file → `die 1 "jail: RUSTMAD_BASE_TXZ <path> is missing"`.

- [ ] **Step 1: Write failing tests** in `test-jail.sh`: `base_txz_local_no_fetch` (fake `fetch` logs; with `RUSTMAD_BASE_TXZ=$TMP/base.txz` the log has no `fetch`, `tar -xf $TMP/base.txz` is called); `base_txz_missing_dies` (exit 1, message names the path).
- [ ] **Step 2: Run** `sh installer/tests/test-jail.sh` — Expected: the two new checks FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `sh installer/tests/run.sh` — Expected: ALL OK. `shellcheck installer/lib/backend/jail.sh` clean.
- [ ] **Step 5: Commit** `feat(installer): local base.txz for jails`

### Task 2: Local package repository for templates

**Files:** Modify `deploy/provision-lib.sh`, `installer/install.sh` (`provision()` passes the variable through `env -i`); Test `installer/tests/test-templates.sh`

**Interfaces:**
- Produces: `RUSTMAD_PKG_REPO=<host dir>` (a `pkg repo` folder). In `provision-lib.sh`, before the first `pkg_add`: nullfs-mount it read-only at `<jail root>/var/cache/rustmad-pkg` (host side, `mount -t nullfs -o ro`, target checked with realpath like `share_rw`), write into the jail `/usr/local/etc/pkg/repos/FreeBSD.conf` = `FreeBSD: { enabled: no }` and `rustmad.conf` = `rustmad: { url: "file:///var/cache/rustmad-pkg", enabled: yes }`; `pkg_add` → `pkg -j $JAIL install -y -r rustmad ...`; an `EXIT` trap unmounts.
- `pkg_add` with a package absent from the repo → exit 1, message `provision: package <name> is not in the local repository` (check with `pkg -j $JAIL rquery -r rustmad %n <name>` first) — Review Focus 4.

- [ ] **Step 1: Write failing tests:** `local_repo_mounted_and_used` (fake `mount`, `pkg`, `jexec`: mount ro of the repo dir, both repo files put, `install -y -r rustmad nginx`, unmount at exit); `local_repo_missing_package_named` (fake `rquery` returns nothing for `kiwix-tools` → exit 1, message names it); `no_repo_unchanged` (without the variable the old argv `pkg -j <jail> install -y nginx`).
- [ ] **Step 2: Run** `sh installer/tests/test-templates.sh` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `sh installer/tests/run.sh` — Expected: ALL OK; shellcheck clean.
- [ ] **Step 5: Commit** `feat(installer): local pkg repository for the templates`

### Task 3: Prebuilt binaries

**Files:** Modify `deploy/provision-lib.sh`, `deploy/{rustmad-core,rustmad-fetch,rustmad-maps,rustmad-mesh,sausagewiki}/freebsd/provision.sh`, `installer/install.sh` (pass `RUSTMAD_PREBUILT_DIR`); Test `installer/tests/test-templates.sh`

**Interfaces:**
- Produces: `install_bin <name> <dest in jail>` in `provision-lib.sh`: with `RUSTMAD_PREBUILT_DIR` set → `put <dest> 755 < $RUSTMAD_PREBUILT_DIR/<name>`; the templates skip `pkg_add rust`, the source copy, `cargo_build` and `rust_cleanup`. Without it: today's build path.
- Binary names in the folder: `rustmad-core`, `rustmad-fetch`, `rustmad-maps`, `rustmad-maps-graph` (if the maps template installs it), `rustmad-mesh`, `sausagewiki`.

- [ ] **Step 1: Write failing tests:** for each of the five templates `prebuilt_<svc>_no_cargo` (fake `jexec`/`pkg`: no `cargo`, no `pkg ... install ... rust`, the binary put to the same path as the build path installs); `prebuilt_missing_binary_dies` (names the file).
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `sh installer/tests/run.sh` — Expected: ALL OK.
- [ ] **Step 5: Commit** `feat(installer): prebuilt rustmad binaries in the templates`

### Task 4: Bundled MQTT broker

**Files:** Create `deploy/mqtt/freebsd/provision.sh`, `deploy/mqtt/freebsd/mosquitto.conf`; Modify `installer/install.sh` (service `mqtt` in the checklist, `deps_order`: maps/fetch/mesh need `mqtt` when no `--mqtt-host`), `installer/lib/deps.sh`; Test `installer/tests/test-install.sh`, `test-templates.sh`, `test-deps.sh`

**Interfaces:**
- Template `mqtt`: `pkg_add mosquitto`; config with `listener 1883 0.0.0.0`, `allow_anonymous false`, `password_file /usr/local/etc/mosquitto/passwd`, `acl_file /usr/local/etc/mosquitto/acl`; `svc_up mosquitto`.
- Installer: when `mqtt` is selected and no `--mqtt-host`: `MQTT_HOST=$ADDR_mqtt`, `MQTT_PASSWORD` new (`openssl rand -hex 24`), then the existing `mqtt_account <mqtt jail>`; the checklist offers `mqtt` "MQTT broker for components" on, and maps/fetch/mesh pull it in.

- [ ] **Step 1: Write failing tests:** `mqtt_template_config` (put of the conf with the three lines above, `pkg install ... mosquitto`); `maps_pulls_mqtt` in `test-deps.sh`; `install_with_bundled_mqtt` in `test-install.sh` (`--services=core,maps,mqtt --yes`, no `--mqtt-host`: maps.toml has `host = "<mqtt addr>"`, `mqtt_account` ran in the mqtt jail, no "needs an MQTT broker" refusal).
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `sh installer/tests/run.sh` — Expected: ALL OK.
- [ ] **Step 5: Commit** `feat(installer): bundled Mosquitto broker`

### Task 5: llama.cpp LLM server that waits for a model

**Files:** Create `deploy/llm/freebsd/rc.d/rustmad_llm`, `deploy/llm/freebsd/llm-wait.sh`; Modify `deploy/llm/freebsd/provision.sh` (`LLM_ENGINE=llamacpp|ollama`, default `ollama` = today), `installer/install.sh` (`RUSTMAD_LLM_ENGINE`; with llamacpp: `PROVIDER_URL=http://$ADDR_llm:8081`, core `chat_base_url = http://$ADDR_llm:8080`), `installer/lib/config.sh` (writes `chat_base_url` when `CHAT_PROVIDER_URL` is set); Test `test-templates.sh`, `test-config.sh`, `images/tests/llm-wait.sh`

**Interfaces:**
- `llm-wait.sh <models dir> <port> [--embedding]`: every 30 s looks for `*.gguf` in the dir; none → keeps waiting (log line once); found → `exec llama-server -m <first by name> --host 0.0.0.0 --port <port> [--embedding]`. A model added later starts the server without a reboot.
- `rustmad_llm` rc script: two daemons (`daemon -r`): chat on 8080 with `/var/db/rustmad-llm/models/chat`, embeddings on 8081 with `.../models/embed`.

- [ ] **Step 1: Write failing tests:** `images/tests/llm-wait.sh` (fake `llama-server` logs argv; `WAIT_ONCE=1`: empty dir → no call; `b.gguf`,`a.gguf` → `-m <dir>/a.gguf --host 0.0.0.0 --port 8081 --embedding`); `llm_template_llamacpp` (pkg `llama-cpp`, rc script put, both models dirs made, no `ollama pull`); `config_chat_base_url` (with `CHAT_PROVIDER_URL` the `[provider]` section has `chat_base_url`).
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `sh installer/tests/run.sh`, `sh images/tests/llm-wait.sh` — Expected: pass.
- [ ] **Step 5: Commit** `feat(installer): llama.cpp LLM server that waits for a model`

### Task 6: ZeroClaw assistant in a jail

**Files:** Create `deploy/zeroclaw/freebsd/provision.sh`, `deploy/zeroclaw/freebsd/rc.d/zeroclaw`; Modify `installer/install.sh` (service `assistant` in the checklist, on; order after `core` and `llm`), `installer/lib/deps.sh`; Test `installer/tests/test-templates.sh`, `test-install.sh`, `test-deps.sh`

**Interfaces:**
- Template `zeroclaw`: user `zeroclaw` (home `/home/zeroclaw`); binary `install_bin zeroclaw /usr/local/bin/zeroclaw` (Task 3) or, without prebuilt, a build of `https://github.com/zeroclaw-labs/zeroclaw` at rev `6e83982` with `CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` (same as `deploy/docker/zeroclaw.Dockerfile`); `~zeroclaw/.zeroclaw/config.toml` rendered from `agent/zeroclaw.toml` the same way as `deploy/docker/zeroclaw-entrypoint.sh` (MCP URLs `http://<core addr>:8090/mcp` and `/mcp/ops` with `Authorization: Bearer <api_token>` / `<agent_ops_token>`), skills from `agent/skills/`; the provider alias `llamacpp.pc` points at `http://<llm addr>:8080/v1` (chat server of Task 5) or at `PROVIDER_URL` when the LLM is external; rc script runs `zeroclaw daemon --host 0.0.0.0` as `zeroclaw` (`daemon -r`).
- Installer: with `assistant` selected: `ZEROCLAW_URL=http://$ADDR_assistant:42617`; the core tokens come from the core config (made first), passed to the template through stdin (never argv); the ZeroClaw gateway token (if the core needs one: `ZEROCLAW_TOKEN`) is generated by the installer and written to both sides.

- [ ] **Step 1: Write failing tests:** `zeroclaw_template_prebuilt` (binary put, no cargo, rc script put, config has both MCP URLs with the core address and Bearer headers, tokens not in any argv of the fake `jexec` log); `zeroclaw_template_external_llm` (provider URL = `PROVIDER_URL`); `assistant_after_core` in `test-deps.sh`; `install_with_assistant` in `test-install.sh` (core config has `zeroclaw_url = "http://<assistant addr>:42617"`).
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `sh installer/tests/run.sh` — Expected: ALL OK.
- [ ] **Step 5: Commit** `feat(installer): ZeroClaw assistant jail template`

### Task 7: Core Status — "waiting for a model"

**Files:** Modify `crates/rustmad-core/src/config.rs` (`ProviderCfg.models_dir: Option<PathBuf>`), the Status page code (LLM line; `grep -rn "provider" crates/rustmad-core/src/ui.rs crates/rustmad-core/src/http.rs`), `locales/*`; `installer/install.sh` (llamacpp: nullfs ro of the llm jail's `models` into the core jail at `/var/db/rustmad/models` via the shares journal, `models_dir` in rustmad.toml); Test `crates/rustmad-core/tests/status_models.rs`, `installer/tests/test-install.sh`

**Interfaces:** `pub fn model_state(dir: &Path) -> ModelState`, `enum ModelState { Waiting, Present(Vec<String>) }` (lists `chat/*.gguf`, `embed/*.gguf`). Status shows "Waiting for a model: put a .gguf file into models/chat and models/embed" when `Waiting`.

- [ ] **Step 1: Write failing tests:** `empty_dir_is_waiting`, `gguf_files_are_present`, `non_gguf_ignored`, `status_page_says_waiting`; installer check `models_share_journal`.
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test status_models` — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `cargo test -p rustmad-core`, `sh installer/tests/run.sh` — Expected: pass.
- [ ] **Step 5: Commit** `feat(core): status shows "waiting for a model"`

### Task 8: Image host network — internal bridge, dnsmasq, pf

**Files:** Create `images/freebsd/overlay/etc/rc.conf.d/rustmad-net`, `images/freebsd/overlay/usr/local/etc/dnsmasq.conf`, `images/freebsd/overlay/etc/pf.conf`; Test `images/tests/freebsd-net.sh`

**Interfaces:**
- rc.conf: `cloned_interfaces="bridge1"`, `ifconfig_bridge1="inet 10.77.0.1/24 up"`, `ifconfig_DEFAULT="SYNCDHCP"` (LAN uplink if any), `gateway_enable=YES`, `pf_enable=YES`, `dnsmasq_enable=YES`, `jail_enable=YES`; installer env file `/usr/local/etc/rustmad/image.env`: `RUSTMAD_JAIL_BRIDGE=bridge1`, `RUSTMAD_BACKEND=jail`, `RUSTMAD_BASE_TXZ=…/dist/base.txz`, `RUSTMAD_PKG_REPO=…/dist/pkg`, `RUSTMAD_PREBUILT_DIR=…/dist/bin`, `RUSTMAD_LLM_ENGINE=llamacpp`.
- dnsmasq: `interface=bridge1`, `dhcp-range=10.77.0.50,10.77.0.250,12h`, `dhcp-host=rustmad-core,10.77.0.10` (proxy lives in the core jail), `domain=jail`, no upstream needed offline.
- pf: `nat on ! bridge1 from 10.77.0.0/24 to any -> (egress)` style for every non-bridge interface; `rdr pass on ! bridge1 proto tcp to port {80 443} -> 10.77.0.10`; also `rdr` on `lo0` for `localhost:443` (kiosk).

- [ ] **Step 1: Write the failing test** `images/tests/freebsd-net.sh`: the files hold the lines above; `pfctl -nf` and `dnsmasq --test` run only when the tools exist (FreeBSD CI), otherwise skipped with a line.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Write the files.** **Step 4: Run** — Expected: pass.
- [ ] **Step 5: Commit** `feat(images): internal jail network for the FreeBSD image`

### Task 9: Answers file and first boot

**Files:** Create `images/freebsd/overlay/usr/local/etc/rc.d/rustmad_firstboot`, `images/freebsd/overlay/usr/local/libexec/rustmad-firstboot.sh`; Modify `installer/install.sh` (`--answers=<file>`); Test `installer/tests/test-answers.sh`, `images/tests/freebsd-firstboot.sh`

**Interfaces:**
- Answers file: `KEY=value` lines, `#` comments; allowed keys: `LANG`, `SERVICES`, `MESH_NODE_URL`, `PROVIDER_URL`, `INDEX`. `install.sh --answers=<f>` validates every line before anything else (unknown key, bad value → `die 2 "answers line <n>: ..."`, Review Focus 5) and then runs as `--yes` with those values.
- First boot (`rc.d`, `REQUIRE: NETWORKING jail dnsmasq`, `BEFORE: getty`): marker `/var/db/rustmad-installer/.image-installed` present → exit. Otherwise on `/dev/ttyv0`: answers file `/boot/efi/rustmad-answers` (EFI partition, editable from any computer) → `install.sh --answers`; none → `install.sh` with dialogs. Env from `image.env`. Success → marker, reboot not needed. Failure → shows the log tail and asks "Run the installer again? [Y/n]"; a re-run passes `--no-reuse` off so half-made jails are reused or replaced (Review Focus 1). The serial console line `RUSTMAD-INSTALL-DONE` or `RUSTMAD-INSTALL-FAILED` is printed for CI.

- [ ] **Step 1: Write failing tests:** `answers_valid_runs_yes`, `answers_unknown_key_dies_before_jails` (no `backend_create` in the mock log), `answers_bad_service_dies`; `firstboot_marker_skips`, `firstboot_answers_file_used`, `firstboot_failure_offers_rerun` (fake installer fails once, answer `y` → second run, marker written once).
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** `sh installer/tests/run.sh`, `sh images/tests/freebsd-firstboot.sh` — Expected: pass.
- [ ] **Step 5: Commit** `feat(images): answers file and first-boot installer`

### Task 10: Distribution build (binaries, package repository, base)

**Files:** Create `images/freebsd/dist.sh`, `images/freebsd/packages.txt` (extra host and jail packages), `images/tests/freebsd-dist.sh`

**Interfaces:**
- `images/freebsd/dist.sh <out dir>` (runs on FreeBSD 15 amd64): `cargo build --release -p rustmad-core -p rustmad-fetch -p rustmad-maps -p rustmad-mesh` (+ the maps graph binary if one exists) → `<out>/bin/`; Sausagewiki built as its template does today → `<out>/bin/sausagewiki`; ZeroClaw at rev `6e83982` (Task 6 flags) → `<out>/bin/zeroclaw`; the package list = every `pkg_add` argument in `deploy/*/freebsd/provision.sh` (except `rust`, `curl` when only used for builds) + `packages.txt` (`mosquitto llama-cpp dnsmasq cage firefox seatd ffmpeg`) → `pkg fetch -d -y -o <out>/pkg <list>` + `pkg repo <out>/pkg`; `fetch` of `base.txz` for 15.0-RELEASE amd64 → `<out>/base.txz`; the rustmad tree (`git archive HEAD`) → `<out>/src.tar`. Prints the size of each part.
- `images/freebsd/dist.sh --list` prints the package list only (Linux-testable).

- [ ] **Step 1: Write the failing test** `images/tests/freebsd-dist.sh`: `--list` output holds `kiwix-tools nginx mosquitto llama-cpp dnsmasq`, not `rust` or `qdrant` (Qdrant is out of the image).
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** the test; shellcheck clean. (The real run is in CI, Task 14.)
- [ ] **Step 5: Commit** `feat(images): FreeBSD distribution build`

### Task 11: Image build

**Files:** Create `images/freebsd/image.sh`, `images/build.sh` (entry: `--os freebsd --arch amd64`), `images/tests/freebsd-image.sh`

**Interfaces:**
- `images/freebsd/image.sh <dist dir> <out dir>` (FreeBSD, root): fetch the official `FreeBSD-15.0-RELEASE-amd64-zfs.raw.xz` VM image; `mdconfig` it; `zpool import -R /mnt/img -t zroot rustmadimg` (new name: the build VM's own pool is also `zroot`); copy `dist/` to `/usr/local/share/rustmad/dist/`, unpack `src.tar` to `/usr/local/share/rustmad/src/`; `pkg -r /mnt/img -R <repo conf for dist/pkg> install -y dnsmasq cage firefox seatd` (host packages from the same local repo); copy `overlay/`; **check: no file under the image root contains a 64-hex token or a private key** (`grep -rEl '[0-9a-f]{64}|PRIVATE KEY'` on `/usr/local/etc` and `/var/db` = none); `zpool export` with the pool renamed back to `zroot` on import (`zpool reguid` not needed); `mdconfig -d`; grow the raw file to 8 GiB (the first boot's `growfs`/`autoexpand` fills the disk); output `rustmad-<ver>-freebsd-amd64.img.xz` (xz -T0) and `.qcow2` (`qemu-img convert -c`), `.sha256`; fail when a file > 2 GiB.
- `--dry-run` prints the steps (Linux-testable with fakes).

- [ ] **Step 1: Write the failing test** `images/tests/freebsd-image.sh` (fakes: `mdconfig`, `zpool`, `pkg`, `xz`, `qemu-img`): the import uses a non-`zroot` name, export happens even when a step fails (trap), the secret check runs before export, size > 2 GiB → exit 1.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** the test; shellcheck.
- [ ] **Step 5: Commit** `feat(images): FreeBSD image build`

### Task 12: Kiosk

**Files:** Create `images/freebsd/overlay/usr/local/etc/rc.d/rustmad_kiosk`, `images/freebsd/overlay/usr/local/libexec/rustmad-kiosk.sh`; Test `images/tests/freebsd-kiosk.sh`

**Interfaces:** rc script after `rustmad_firstboot` and the jails: no `/dev/dri/card*` → exit 0 at once (VM, Review Focus 3); otherwise as user `kiosk` (groups `video`, `seatd`) start `seatd`, then `cage -- firefox --kiosk https://localhost/` after `https://localhost/` answers (max 5 min; meanwhile a local `welcome.html` with the address and next steps). Firefox trusts only this machine's proxy certificate: a policy file `distribution/policies.json` with `Certificates.Install` of the cert copied from the core jail at start.

- [ ] **Step 1: Write the failing test** (fakes `cage`, `curl`, `ls /dev/dri`): no card → no `cage`; card + answer → argv `--kiosk https://localhost/`; policy file holds the cert path.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** — Expected: pass.
- [ ] **Step 5: Commit** `feat(images): kiosk on machines with a display`

### Task 13: Installer iso

**Files:** Create `images/freebsd/iso.sh`, `images/freebsd/iso/rustmad-write-disk.sh`; Test `images/tests/freebsd-iso.sh`

**Interfaces:**
- `images/freebsd/iso.sh <img.xz> <out dir>` (FreeBSD): base = the official `FreeBSD-15.0-RELEASE-amd64-bootonly.iso` (small live system, UEFI + BIOS boot); add `/rustmad/rustmad-<ver>-freebsd-amd64.img.xz` (the image of Task 11: the full distribution, every component) and `/etc/rc.local` that runs `rustmad-write-disk.sh` on the console instead of `bsdinstall`; repack with `xorriso` keeping the boot records (`-boot_image any replay`); output `rustmad-<ver>-freebsd-amd64.iso` + `.sha256`; fail when > 2 GiB (bootonly ≈ 0.45 GiB, so the `.img.xz` must stay ≤ ≈ 1.5 GiB: Task 11 prints its size; over it → ledger ruling: drop the largest optional package first and say which).
- `rustmad-write-disk.sh`: lists disks (`geom disk list`), never the boot medium; asks for a disk and for `yes`; `xz -dc | dd of=/dev/<disk> bs=1m`; then `gpart recover` + reboot. The first boot of the written disk is Task 9's installer.

- [ ] **Step 1: Write failing tests** (fakes `geom`, `dd`, `xz`, `reboot`, `xorriso`): boot medium not offered; `no` → nothing written; `yes` → `dd of=/dev/ada0`; `iso.sh` replays the boot records and refuses > 2 GiB.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** — Expected: pass.
- [ ] **Step 5: Commit** `feat(images): installer iso`

### Task 14: GitHub workflow — build, smoke test, release

**Files:** Create `.github/workflows/images.yml`, `images/smoke-freebsd.sh`

**Interfaces:**
- Workflow on `push: tags: ['v*']` and `workflow_dispatch`. Job `freebsd-amd64` (`ubuntu-latest`): `vmactions/freebsd-vm` (release `15.0`, memory 8 GiB, disk ≥ 40 GiB) runs `images/freebsd/dist.sh` + `images/freebsd/image.sh` + `images/freebsd/iso.sh`, the artifacts copied out; then on the runner `images/smoke-freebsd.sh` (the `.img.xz`, and once the `.iso` installing onto an empty 16 GiB disk); on a tag `gh release upload <tag> images/out/*` (create the release if absent).
- `smoke-freebsd.sh <img.xz>`: copy, write a test answers file (`SERVICES=core,kiwix,sausagewiki,fetch,maps,mesh,mqtt,llm,assistant`, `LANG=en`) into the EFI partition with `mtools` (`mcopy -i img@@<offset>`), boot `qemu-system-x86_64 -enable-kvm -m 6G -smp 4 -nic user,restrict=on,hostfwd=tcp::8443-:443` with OVMF and serial on stdio; wait (≤ 40 min) for `RUSTMAD-INSTALL-DONE`; checks: `https://localhost:8443/` 200; the token (printed to serial only when the answers file has `SMOKE=1`, a key allowed for CI) works on `/ops/zim/sources`; Status text "Waiting for a model"; second copy → different token and TLS fingerprint. `restrict=on` = no outside network for the guest.

- [ ] **Step 1:** Write both files; `shellcheck images/smoke-freebsd.sh`; validate the workflow with `actionlint` if present.
- [ ] **Step 2:** Push the branch (ask the user first) and run the workflow by hand (`workflow_dispatch`) — Expected: green, artifacts ≤ 2 GiB, smoke `SMOKE OK`. Each failure → systematic-debugging, fix in the owning task's files with a test first.
- [ ] **Step 3: Commit** `ci(images): build, smoke-test and release the FreeBSD image`

### Task 15: Docs

**Files:** Create `docs/images.md`; Modify `README.md` (Install table: "Ready OS image (FreeBSD)"), `docs/install.md` (link), `ROADMAP.md`

- [ ] **Step 1:** Write: download from the release, check SHA-256, write (`dd`, Rufus/balenaEtcher, Proxmox import of the qcow2), the first boot (dialogs; answers file format with an example), the internal network and ports, adding a model (`models/chat`, `models/embed`), what the image holds. **Step 2:** `cargo test --workspace`, `sh installer/tests/run.sh`, every `images/tests/*.sh` — Expected: all pass. **Step 3: Commit** `docs(images): FreeBSD image`
