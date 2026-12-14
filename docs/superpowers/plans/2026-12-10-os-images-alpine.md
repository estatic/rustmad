# OS images (Alpine) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Alpine Linux images (VM amd64/arm64, Raspberry Pi arm64, installer iso amd64) that boot into a running, empty rustmad on Docker Compose.

**Architecture:** The installer (`rustmad-install`, Docker mode) learns to run fully offline with prebuilt container images and bundled services (MQTT broker, two llama.cpp servers waiting for a model, nginx TLS proxy). The image build produces a root file system with `apk --root`, the saved container images and a first-boot OpenRC service; at the first boot that service loads the images and runs the installer — so every machine gets its own secrets with no rekey logic. The iso is a live system that writes the amd64 image to a chosen disk.

**Tech Stack:** Rust (rustmad-install, rustmad-core), POSIX sh (build and first-boot scripts), Alpine `apk`, OpenRC, Docker + compose plugin, `docker buildx` (multi-arch), QEMU (tests), `cage` + Chromium (kiosk).

**Spec:** `docs/superpowers/specs/2026-12-10-os-images-design.md` (FreeBSD images: a separate plan).

**Branch:** `images-alpine`, a new git worktree cut from `zim-catalog` (newest code; not merged yet).

## Global Constraints

- Architectures: amd64 (x86_64) and arm64 (aarch64); Docker platforms `linux/amd64`, `linux/arm64`.
- The image holds no model, no book, no map region.
- Secrets are made at the first boot of each machine, never at build time.
- No network needed at the first boot or later.
- Compressed image ≤ 2 GiB.
- Search index `disk`; no Qdrant, no SearXNG.
- Services listen inside the compose network only; the host publishes nginx 443 (and 80 → redirect) only.
- English default (docs, messages); locale keys en+ru for every new UI string.
- Build and smoke scripts: POSIX sh, shellcheck clean; Rust: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` (no pipe after clippy).

## Review Focus

1. Two machines from the same image: every token, password and TLS key differs (test in Task 8).
2. First boot interrupted (power cut mid-way): the next boot finishes it, never half-configured twice (marker written last; Task 6 test).
3. Disk bigger or equal to the image: grow step is a no-op when there is no free space (Task 6 test).
4. No model file: llama containers stay up in "waiting" and the Status page says so; a `.gguf` put in later is picked up without a reboot (Tasks 2, 3).
5. Meshtastic USB device absent: the mesh service still starts (no `devices:` failure) (Task 2 test).

---

### Task 1: Prebuilt images and the offline mode of the installer

**Files:**
- Modify: `crates/rustmad-install/src/answers.rs` (flags), `crates/rustmad-install/src/compose.rs`, `crates/rustmad-install/src/main.rs`
- Test: `crates/rustmad-install/tests/image_mode.rs`

**Interfaces:**
- Produces: flag `--prebuilt <tag>` → `Answers.prebuilt: Option<String>`; with it every rustmad service in compose has `image: rustmad/<svc>:<tag>` and **no** `build:`; `main` skips `docker compose build` and `git`-repo checks; `--repo` not required.
- Produces: flag `--bundle` → `Answers.bundle: bool` (Tasks 2–3 read it).

- [ ] **Step 1: Write failing tests** `prebuilt_compose_has_images_and_no_build` (render with `prebuilt: Some("0.1.0")`, components maps, mesh, fetch, assistant, wiki: every service block has `image: rustmad/<svc>:0.1.0`, the text has no `build:`), `parse_args_prebuilt_and_bundle` (`--prebuilt 0.1.0 --bundle` → fields set; `--prebuilt` without value → Err).
- [ ] **Step 2: Run** `cargo test -p rustmad-install --test image_mode` — Expected: FAIL (no field `prebuilt`).
- [ ] **Step 3: Implement.** Image names: `rustmad/core`, `rustmad/fetch`, `rustmad/maps`, `rustmad/mesh`, `rustmad/wiki`, `rustmad/assistant`. In `main`, prebuilt → no build step, `docker compose up -d` only.
- [ ] **Step 4: Run** `cargo test -p rustmad-install` — Expected: all pass.
- [ ] **Step 5: Commit** `feat(install): prebuilt container images, offline install`

### Task 2: Bundled services in compose — MQTT, LLM servers, proxy

**Files:**
- Modify: `crates/rustmad-install/src/compose.rs`, `crates/rustmad-install/src/config.rs`, `crates/rustmad-install/src/components.rs`
- Create: `deploy/docker/mosquitto-entrypoint.sh`, `deploy/docker/llama-wait.sh`, `deploy/docker/nginx.conf.tmpl`
- Test: `crates/rustmad-install/tests/bundle.rs`

**Interfaces:**
- Consumes: `Answers.bundle` (Task 1).
- Produces: compose services `mqtt` (`eclipse-mosquitto:2`), `llm-chat` and `llm-embed` (`ghcr.io/ggml-org/llama.cpp:server`, entrypoint `llama-wait.sh`), `proxy` (`nginx:alpine`, ports `443:443`, `80:80`). Folders under the install dir: `models/chat/`, `models/embed/`, `tls/`, `mqtt/`.
- Produces: with `bundle`, answers are fixed: MQTT host `mqtt`, port 1883, user `rustmad`, password = new token (file `mqtt/rustmad.pw`, mode 600); provider `base_url = http://llm-embed:8080/v1`, `chat_base_url = http://llm-chat:8080/v1`; `[llm]` provider `local` → `llm-chat`; TLS: self-signed cert for `rustmad.local` + `localhost` made by the installer (`rcgen` crate or `openssl` on the host — pick `rcgen`, no host tool) into `tls/`.

- [ ] **Step 1: Write failing tests**
  - `bundle_adds_mqtt_llm_proxy` — services `mqtt`, `llm-chat`, `llm-embed`, `proxy` present; only `proxy` has `ports:`; core has no `ports:` under bundle.
  - `bundle_secrets_are_fresh_per_install` — two installs into two temp dirs: MQTT password, core tokens, fetch token, TLS key all differ.
  - `bundle_mqtt_password_same_in_every_file` — the password in `mqtt/rustmad.pw`, `rustmad.toml [mqtt]`, `fetch.toml [mqtt]`, maps and mesh tomls is one value.
  - `mesh_without_usb_device_starts` — the mesh block has no hard `devices:` entry; the serial device comes through `device_cgroup_rules` + `/dev` bind (so a missing `/dev/ttyACM0` does not fail `up`).
  - `llama_wait_script` — `sh deploy/docker/llama-wait.sh` with `MODELS=<empty dir>` and `LLAMA_SERVER=<fake that records argv>` and `WAIT_ONCE=1` exits 0 without calling the fake; with `a.gguf` in the dir it calls the fake with `-m <dir>/a.gguf --host 0.0.0.0 --port 8080` (plus `--embedding` when `EMBED=1`).
- [ ] **Step 2: Run** `cargo test -p rustmad-install --test bundle` — Expected: FAIL.
- [ ] **Step 3: Implement.**
  - `mosquitto-entrypoint.sh`: copy `rustmad.pw` → hash with `mosquitto_passwd -U` into `/mosquitto/data/passwd`, ACL `user rustmad` / `topic readwrite rustmad/#`, `allow_anonymous false`, exec mosquitto.
  - `llama-wait.sh`: loop every 30 s until a `*.gguf` exists in `$MODELS`, then `exec $LLAMA_SERVER -m <first by name> ...`. A model added later starts the server without a reboot (Review Focus 4).
  - `nginx.conf.tmpl`: 80 → 301 https; 443 → `core:8090`, `/kiwix/` → `kiwix:8080`, `/wiki/` → `wiki:8080` (same paths as `deploy/proxy` for jails).
- [ ] **Step 4: Run** `cargo test -p rustmad-install` and `shellcheck deploy/docker/*.sh` — Expected: pass, clean.
- [ ] **Step 5: Commit** `feat(install): bundled MQTT, llama.cpp servers and TLS proxy for images`

### Task 3: Core Status — "waiting for a model"

**Files:**
- Modify: `crates/rustmad-core/src/config.rs` (`ProviderCfg.models_dir: Option<PathBuf>`), the Status page code (the LLM line; find it with `grep -rn "provider" crates/rustmad-core/src/ui.rs crates/rustmad-core/src/http.rs`), `locales/*` (en, ru)
- Modify: `crates/rustmad-install/src/config.rs` (bundle writes `models_dir = "/var/db/rustmad/models"`; compose mounts `./models:/var/db/rustmad/models:ro` into core)
- Test: `crates/rustmad-core/tests/status_models.rs`

**Interfaces:**
- Produces: `pub fn model_state(dir: &Path) -> ModelState` with `enum ModelState { Waiting, Present(Vec<String>) }` (`Present` lists `chat/*.gguf` and `embed/*.gguf` names); the Status page shows "Waiting for a model: put a .gguf file into models/chat and models/embed" when `Waiting` and the provider does not answer.

- [ ] **Step 1: Write failing tests** `empty_dir_is_waiting`, `gguf_files_are_present` (chat/a.gguf, embed/b.gguf → names), `non_gguf_ignored`, `status_page_says_waiting` (render with an unreachable provider and an empty models dir → text contains the locale string).
- [ ] **Step 2: Run** `cargo test -p rustmad-core --test status_models` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p rustmad-core` — Expected: pass.
- [ ] **Step 5: Commit** `feat(core): status shows "waiting for a model"`

### Task 4: Multi-arch container images, saved for the image

**Files:**
- Create: `images/containers.sh`, `images/lib.sh` (shared: `log`, `die`, version from `Cargo.toml`), `images/tests/containers.sh`
- Modify: `deploy/docker/*.Dockerfile` only if a build breaks on arm64

**Interfaces:**
- Produces: `images/containers.sh <arch> <out dir>` → `<out>/containers-<arch>.tar.zst` (one `docker save` of all images: `rustmad/{core,fetch,maps,mesh,wiki,assistant}:<version>`, `ghcr.io/kiwix/kiwix-serve` (the tag from `compose.rs` `KIWIX_IMAGE`), `eclipse-mosquitto:2`, `ghcr.io/ggml-org/llama.cpp:server`, `nginx:alpine`), and `<out>/rustmad-install-<arch>` (static musl binary, built in `rust:alpine` with buildx for the platform).
- Prints the size of every image; fails if the tar is over 1.4 GiB (room for the OS within 2 GiB).

- [ ] **Step 1: Write the failing test** `images/tests/containers.sh`: with a fake `docker` (logs argv), `containers.sh arm64 $TMP` calls `buildx build --platform linux/arm64 --load` for each Dockerfile, `pull --platform linux/arm64` for each third-party image, and one `save`; unknown arch → exit 2.
- [ ] **Step 2: Run** `sh images/tests/containers.sh` — Expected: FAIL (no script).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the test, `shellcheck images/*.sh images/tests/*.sh`, then the real build `sh images/containers.sh amd64 images/out` — Expected: tar made, size printed ≤ 1.4 GiB. Real arm64 build: run it in the background (QEMU emulation; long). If the llama.cpp server image has no arm64 variant: build `llama-server` from source in a Dockerfile `deploy/docker/llama.Dockerfile` (ledger ruling).
- [ ] **Step 5: Commit** `feat(images): multi-arch container images saved for the OS image`

### Task 5: Alpine root file system and VM disk image

**Files:**
- Create: `images/alpine/rootfs.sh`, `images/alpine/disk.sh`, `images/build.sh`, `images/alpine/overlay/` (files copied into the root: `etc/init.d/rustmad-firstboot`, `etc/motd`, `etc/hostname` = `rustmad`), `images/tests/alpine.sh`
- Docs: `docs/images.md`

**Interfaces:**
- Produces: `images/build.sh --os alpine --arch amd64|arm64 --format vm|rpi|iso` (Tasks 5, 9, 10) → `images/out/rustmad-<ver>-alpine-<arch>-<format>.{qcow2,img.xz,iso}` + `.sha256`.
- `rootfs.sh <arch> <root dir> <flavor vm|rpi>`: `apk --root --initdb --arch <x86_64|aarch64> --keys-dir ... add alpine-base openrc docker docker-cli-compose e2fsprogs e2fsprogs-extra sfdisk avahi chrony <kernel>`; kernel `linux-virt` (vm), `linux-rpi` (rpi). Enables services: docker, avahi-daemon, chronyd, rustmad-firstboot (default runlevel). Copies `containers-<arch>.tar.zst` and `rustmad-install-<arch>` into `/usr/local/share/rustmad/` and `/usr/local/bin/rustmad-install`.
- `disk.sh` (vm): GPT: ESP 128 MiB FAT32 (`grub-efi`, removable path `EFI/BOOT/BOOTX64.EFI` / `BOOTAA64.EFI`), root ext4 3 GiB (label `rustmad-sys`), data ext4 256 MiB (label `rustmad-data`, grown at first boot), mounted at `/var/lib/rustmad`. Output qcow2 (`qemu-img convert -c`) and raw `.img.xz`.
- Runs as root (loop devices); arm64 on an amd64 build machine needs `qemu-user-static` binfmt (checked, clear error if missing).

- [ ] **Step 1: Write the failing test** `images/tests/alpine.sh`: with fake `apk`, `sfdisk`, `mkfs.*`, `losetup`, `mount`, `grub-install`, `qemu-img` (all log argv): `rootfs.sh aarch64 ...` passes `--arch aarch64` and `linux-virt`; flavor rpi passes `linux-rpi`; `rc-update add rustmad-firstboot default` is in the chroot log; no file under the root contains a 64-hex token (`grep -rEq '[0-9a-f]{64}'` on the overlay = none); `build.sh --os netbsd` → exit 2.
- [ ] **Step 2: Run** `sh images/tests/alpine.sh` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the test and shellcheck; then the real build `doas sh images/build.sh --os alpine --arch amd64 --format vm` — Expected: qcow2 and `.img.xz` made, `.img.xz` ≤ 2 GiB.
- [ ] **Step 5: Commit** `feat(images): Alpine root file system and VM disk image`

### Task 6: First boot

**Files:**
- Create: `images/alpine/overlay/etc/init.d/rustmad-firstboot`, `images/alpine/overlay/usr/local/libexec/rustmad-firstboot.sh`, `images/tests/firstboot.sh`

**Interfaces:**
- Consumes: Tasks 1–5 (installer flags, tar, binary, labels).
- `rustmad-firstboot.sh` steps, each idempotent: (1) grow the data partition to the end of the disk (`sfdisk -N` + `resize2fs`; no free space → skip); (2) `zstd -dc containers.tar.zst | docker load` (skipped when every `rustmad/*:<ver>` image is present); (3) `rustmad-install --yes --mode docker --dir /var/lib/rustmad/install --prebuilt <ver> --bundle --index disk --lang en`; (4) `docker compose up -d`; (5) write `/etc/issue` and `/var/lib/rustmad/welcome.txt`: `https://rustmad.local/`, the IPv4 address, the admin token, next steps (add a model, add books). (6) **Last:** marker `/var/lib/rustmad/.firstboot-done`. Later boots: marker present → only `docker compose up -d`.

- [ ] **Step 1: Write failing tests** (fakes for `sfdisk`, `resize2fs`, `docker`, `rustmad-install`, `zstd`):
  - `fresh_boot_runs_all_steps_in_order`;
  - `interrupted_after_install_resumes` — fake `docker compose up` fails once: no marker; the second run does not call the installer again if its config exists, runs `up`, writes the marker;
  - `no_free_space_skips_grow` — fake `sfdisk --list-free` prints nothing → no `resize2fs`;
  - `marker_present_only_starts`;
  - `welcome_has_address_and_token` — `/etc/issue` and `welcome.txt` hold the address and the admin token (the local console and the kiosk are the owner's screen); the token is never written to a network-readable place (`/var/lib/rustmad/install` stays mode 700).
- [ ] **Step 2: Run** `sh images/tests/firstboot.sh` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the test and shellcheck — Expected: pass, clean.
- [ ] **Step 5: Commit** `feat(images): first boot — grow data, load images, install, start`

### Task 7: Kiosk

**Files:**
- Create: `images/alpine/overlay/etc/init.d/rustmad-kiosk`, `images/alpine/overlay/usr/local/libexec/rustmad-kiosk.sh`, `images/tests/kiosk.sh`
- Modify: `images/alpine/rootfs.sh` (`--kiosk`: packages `cage seatd chromium mesa-dri-gallium font-dejavu`, user `kiosk` in groups `seat video input`, service enabled)

**Interfaces:**
- Produces: `rootfs.sh ... --kiosk`; on: `rpi` and `iso` targets; off: `vm`.
- `rustmad-kiosk.sh`: waits until `https://localhost/` answers (max 5 min, shows `welcome.txt` text page meanwhile via a local file URL), then `cage -- chromium --kiosk --ignore-certificate-errors-spki-list=<spki of tls/cert> https://localhost/`. The SPKI hash is read from the machine's own cert (made at first boot), so only that cert is trusted.

- [ ] **Step 1: Write the failing test** — fake `cage`, `curl`, `openssl`: argv has `--kiosk`, the SPKI value from the fake cert, URL `https://localhost/`; `curl` never answers → after the timeout it still starts on the welcome file.
- [ ] **Step 2: Run** `sh images/tests/kiosk.sh` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** test, shellcheck; image size check with `--kiosk` (amd64 vm built with kiosk once) ≤ 2 GiB.
- [ ] **Step 5: Commit** `feat(images): kiosk — cage and Chromium on the local interface`

### Task 8: Smoke test in QEMU (amd64, arm64)

**Files:**
- Create: `images/smoke.sh`

**Interfaces:**
- `images/smoke.sh <qcow2> <arch>`: copies the image, boots it in QEMU (amd64 with KVM if present; arm64 with `qemu-system-aarch64 -M virt -cpu max` + AAVMF/`edk2-aarch64` firmware), user networking with `hostfwd` 8443→443, `-nic none` variant for the offline run; waits up to 20 min (amd64) / 90 min (arm64 TCG) for `https://localhost:8443/` → 200.
- Checks: `/ops/zim/sources` with the token from the guest (read over the serial console line `RUSTMAD-TOKEN <hex>` printed by firstboot to `/dev/console` — only the smoke run sets `RUSTMAD_SMOKE=1` in the kernel cmdline to print it); Status text contains "Waiting for a model"; two boots of two copies give two different tokens and two different TLS certificate fingerprints; the offline boot (`-nic none` + a serial check of `docker ps` count) reaches all services running.

- [ ] **Step 1:** Write `smoke.sh`; shellcheck clean.
- [ ] **Step 2: Run** `sh images/smoke.sh images/out/rustmad-*-alpine-amd64-vm.qcow2 amd64` — Expected: `SMOKE OK` and every check line `ok`. Any failure → systematic-debugging, fix in the owning task's files with a test first.
- [ ] **Step 3: Run** the same for arm64 in the background — Expected: `SMOKE OK`.
- [ ] **Step 4: Commit** `test(images): QEMU smoke test, online and offline, unique secrets`

### Task 9: Raspberry Pi image (arm64)

**Files:**
- Modify: `images/alpine/disk.sh` (`rpi` layout), `images/alpine/rootfs.sh` (`linux-rpi raspberrypi-bootloader`), `images/tests/alpine.sh`
- Create: `images/alpine/rpi/config.txt`, `images/alpine/rpi/cmdline.txt`

**Interfaces:**
- `rpi` layout: MBR; FAT32 boot 256 MiB (firmware, `config.txt` with `arm_64bit=1`, `kernel=vmlinuz-rpi`, `initramfs initramfs-rpi`, `dtoverlay=vc4-kms-v3d`), root ext4 3 GiB, data ext4 (grown at first boot). Kiosk on. Output `.img.xz`.

- [ ] **Step 1: Write failing tests** in `images/tests/alpine.sh`: `rpi` → `sfdisk` gets a `dos` label with three partitions, `config.txt` copied, `linux-rpi` installed, kiosk packages present.
- [ ] **Step 2: Run** — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** tests; real build `doas sh images/build.sh --os alpine --arch arm64 --format rpi` — Expected: `.img.xz` ≤ 2 GiB. Boot on a real Pi 5 is the user's check (QEMU has no Pi 5): write the steps into `docs/images.md`.
- [ ] **Step 5: Commit** `feat(images): Raspberry Pi image`

### Task 10: Installer iso (amd64)

**Files:**
- Create: `images/alpine/iso.sh`, `images/alpine/iso/rustmad-install-disk.sh`, `images/tests/iso.sh`

**Interfaces:**
- The iso is an Alpine live system (`mkimage.sh` profile built from `aports/scripts`, or `xorriso` over the `alpine-virt` iso + an apkovl) holding the amd64 raw image with kiosk (`rustmad-<ver>-alpine-amd64-kiosk.img.xz`) and `rustmad-install-disk.sh`, started on tty1.
- `rustmad-install-disk.sh`: lists disks (`lsblk -dno NAME,SIZE,MODEL`, removable and the boot medium excluded), asks for one, asks to type `yes`, `xz -dc | dd of=/dev/<disk> bs=4M conv=fsync`, then reboot. Never writes to the boot medium. **Keep data:** when the chosen disk already has the partitions `rustmad-sys` and `rustmad-data`, it offers "update the system, keep the data" and writes only the ESP and `rustmad-sys` partitions from the image (offsets from the image's partition table); the data partition is not touched (spec: a new image keeps the data partition).

- [ ] **Step 1: Write failing tests** with fake `lsblk`, `dd`, `xz`, `reboot`, `sfdisk`: the boot medium is not offered; answer `no` → nothing written; answer `yes` → `dd of=/dev/sdb`; a disk with `rustmad-data` + answer "update" → `dd` only to the ESP and `rustmad-sys` partitions, never to `rustmad-data`.
- [ ] **Step 2: Run** `sh images/tests/iso.sh` — Expected: FAIL. **Step 3: Implement.** **Step 4: Run** tests; real build; QEMU: boot the iso with an empty 16 GiB disk, install, reboot from the disk, then `images/smoke.sh` on that disk — Expected: `SMOKE OK`.
- [ ] **Step 5: Commit** `feat(images): installer iso`

### Task 11: Docs and README

**Files:**
- Modify: `docs/images.md` (build requirements: Linux, root, docker buildx, qemu-user-static, ~30 GiB free; every `build.sh` form; writing an image: `dd`, Raspberry Pi Imager "custom image", VM import; first boot; where data lives; adding a model by hand until the filling task exists), `README.md` (Install table: row "Ready OS image (Alpine)"), `docs/install.md` (link).

- [ ] **Step 1:** Write the docs. **Step 2:** `cargo test --workspace` and `sh installer/tests/run.sh` and every `images/tests/*.sh` — Expected: all pass. **Step 3: Commit** `docs(images): build and use the Alpine images`
