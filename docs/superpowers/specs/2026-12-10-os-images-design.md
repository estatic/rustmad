# OS images: rustmad as a ready-to-install system (iso / img)

Status: design, revised 2026-12-11 (installer at first boot, full offline distribution,
GitHub Releases; FreeBSD amd64 first).

## Intent

A person writes one file to a disk, an SD card or a VM and boots it. On the first boot the
**rustmad installer starts by itself**: the person picks the language, the components, the
Meshtastic node, the LLM server — the same questions as a normal install. The installer
takes everything from the image: **no network is needed**. After it, every service runs and
the interface opens. The system is empty: no LLM model, no books, no map regions (filling
is a separate task).

Target hardware: a simple laptop (amd64), a cyberdeck on a Raspberry Pi (arm64), a virtual
machine (amd64, arm64).

Two base systems: **FreeBSD** (jails, `installer/install.sh`) and **Alpine Linux** (Docker
Compose, `rustmad-install`). FreeBSD is done first; Alpine is a separate, later plan (its
Task 1 — prebuilt container images in `rustmad-install` — is on branch `images-alpine`).

## Goals

- Images for both systems and both architectures:

  | Image | Use |
  |---|---|
  | amd64 `.iso` | laptop: boots the live system, installs it to the disk, then the first-boot installer |
  | amd64 `.img` | USB stick or disk, boots directly |
  | VM disk `.qcow2` (+ the `.img`), amd64 and arm64 | Proxmox, bhyve, QEMU |
  | arm64 `.img` | Raspberry Pi 4/5 (cyberdeck) |

- The first boot runs the installer on the console (bsddialog on FreeBSD, the text prompts of
  `rustmad-install` on Alpine). An answers file on the boot partition (`rustmad-answers`)
  runs it without questions (VMs, CI).
- Full offline install: the image holds the distribution — the base system for jails, every
  package the services need (a local package repository), the prebuilt rustmad binaries,
  the configs and templates.
- After the install: all chosen services run, the kiosk (laptop, Raspberry Pi) shows the
  interface; the empty state says "no model", "the library is empty", with the next step.
- Built on GitHub Actions on a version tag; the images and their SHA-256 files are attached
  to the GitHub Release.

## Non-goals

- Models, books, map regions in the image.
- Updates in place (a new version: a new image, or the normal installer).
- Wi-Fi setup in the interface (the installer may ask for it later; v1: Ethernet or the
  system tools).

## Anti-goals

- The same secrets in every copy. (Met by design: the installer makes them on the device.)
- The install needs the internet.
- A full desktop: the screen shows rustmad only (kiosk).

## Constraints

- Architectures amd64 and arm64.
- Every release file ≤ 2 GiB (GitHub Releases limit per file): compressed images.
- The installers stay the one way to install: the image only gives them local sources.
  New installer options: a local package repository, a local base system, prebuilt binaries.
- Search index `disk`; Qdrant and SearXNG are not in the image.

## Approaches

1. Images with everything installed, secrets replaced at the first boot. Dropped: a rekey
   script must know every secret of every service; choices are fixed at build time.
2. **Image with the distribution, the installer runs at the first boot (chosen).** The
   existing installers do the work on the device; secrets and choices are the user's.
3. A small image that downloads at the first boot. Dropped: needs the network (cyberdeck).

## FreeBSD image

- Base: FreeBSD 15 RELEASE, **ZFS root** (the `jail` backend needs ZFS and a bridge).
- **Internal network for jails:** `bridge1` with no physical member, `10.77.0.1/24` on the
  host; `dnsmasq` on the host gives the jails addresses (DHCP) and names. pf: NAT from the
  jails to the outside when an uplink exists; `rdr` of 80/443 on every host interface to the
  proxy jail. So jails work with no LAN DHCP server and no network at all.
- **Local sources** (in `/usr/local/share/rustmad/dist/`):
  - `base.txz` of the same FreeBSD version (the `jail` backend unpacks it);
  - `pkg/` — a pkg repository (`pkg repo`) with every package the templates install
    (nginx, kiwix-tools, mosquitto, llama-cpp, ffmpeg, … and their dependencies), mounted
    read-only into each jail during provisioning;
  - `bin/` — the prebuilt rustmad binaries (core, fetch, maps, mesh) and Sausagewiki;
  - the rustmad tree (templates, configs, themes, agent files) at `/usr/local/share/rustmad/src`.
- `install.sh` options (environment): `RUSTMAD_BASE_TXZ`, `RUSTMAD_PKG_REPO`,
  `RUSTMAD_PREBUILT_DIR`. With them nothing is fetched or compiled; without them it works as
  today.
- New service templates: `zeroclaw` (the assistant in its own jail, as on the reference host), `mqtt` (Mosquitto; the installer makes the `rustmad` account) and
  `llm` with llama.cpp (`llama-server`, chat and embeddings, each waits for a `.gguf` in its
  models folder; replaces Ollama in the image).
- First boot: an rc script on `/dev/ttyv0` before `getty`: runs `install.sh` (dialogs, or the
  answers file), writes a marker when it ends with success; failure → shows the log and
  offers to run it again. Later boots: normal start.
- Kiosk: `cage` + Firefox on the host (laptop and Raspberry Pi images; not in VM images).

## Alpine image (later plan)

Alpine root (`apk --root`), Docker, the saved container images (`docker load`),
`rustmad-install` (static) runs at the first boot with `--prebuilt`. Bundled compose services:
MQTT, llama.cpp servers, nginx. Built rootless in an Alpine container.

## Build (GitHub Actions)

- Workflow `images.yml` on tags `v*` (and by hand): one job per image.
- FreeBSD: in a FreeBSD VM on the Linux runner (KVM): build the rustmad binaries, fetch the
  packages into the local repository (`pkg fetch -d` + `pkg repo`), make the ZFS image
  (`makefs -t zfs` + `mkimg`, or the release tools), write the distribution into it.
  arm64: the same with the arm64 package set and binaries (later step).
- Smoke test in the same workflow: boot the image in QEMU with an answers file, wait for the
  install to finish, check the services and the interface over HTTPS, then attach the files
  to the release.

## Acceptance

For each image, in QEMU with an answers file (CI) and once by hand with the dialogs:

- the install ends with no network attached;
- every chosen service runs; `https://<vm>/` answers 200; the token works on `/ops/zim/sources`;
- Status shows the LLM "waiting for a model" and an empty library;
- two installs from one image have different tokens and TLS keys;
- every release file ≤ 2 GiB.

## Known risks

- The `jail` backend hung the kernel once on the reference host (2026-11-19, with Sylve
  present). On the image it is the only backend; test it in QEMU on every build.
- `kiwix-tools` and `cage`/Firefox for FreeBSD arm64: packages unconfirmed.
- ZFS image building in CI (`makefs -t zfs` is new in 14.x/15.x).
- The size of the package repository (ffmpeg, Firefox) against 2 GiB.

## Left to the builder

- Exact CI action for the FreeBSD VM, image tools, partition sizes.
- The answers file format (proposal: the installer's environment variables, one per line).
- Order after FreeBSD amd64 VM: amd64 `.img`/iso, then arm64, Raspberry Pi; Alpine plan.

## Calls made without asking (check them)

- Internal jail network with dnsmasq and pf (needed for offline jails).
- llama.cpp instead of Ollama in the image.
- Kiosk instead of a desktop; VM images without a kiosk.
- An answers file for runs without questions.
