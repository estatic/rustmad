# Ready OS image (FreeBSD)

A complete system on one disk: FreeBSD 15 with every rustmad component in its own jail.
It installs **without network**: the image holds the distribution (prebuilt binaries, a
package repository, the jail base). At the first boot the rustmad installer runs and asks
the same questions as a normal install.

For: a simple laptop or mini PC (amd64) and virtual machines. arm64 (Raspberry Pi) and an
Alpine Linux image come later.

## Files of a release

| File | Use |
|---|---|
| `rustmad-<ver>-freebsd-amd64.img.xz` | write to a disk or USB stick, boot from it |
| `rustmad-<ver>-freebsd-amd64.qcow2` | import into a virtual machine (Proxmox, QEMU, virt-manager) |
| `rustmad-<ver>-freebsd-amd64.iso` | installer: boot it, choose a disk, it writes the image there |
| `rustmad-<ver>-freebsd-amd64-bin.tar.xz` | the FreeBSD 15 binaries alone, for an install on your own FreeBSD host: unpack and pass the dir as `RUSTMAD_PREBUILT_DIR` to the installer |
| `*.sha256` | checksums |

Download from the GitHub release page. Check the file:

```sh
sha256sum -c rustmad-<ver>-freebsd-amd64.sha256      # Linux
shasum -a 256 -c rustmad-<ver>-freebsd-amd64.sha256  # macOS
```

## Write and boot

- **USB stick or disk, Linux:** `xz -dc rustmad-<ver>-freebsd-amd64.img.xz | sudo dd of=/dev/sdX bs=1M status=progress` (`sdX` — the whole disk, not a partition; everything on it is erased).
- **Windows or macOS:** balenaEtcher or Rufus take the `.img.xz` directly.
- **Installer iso:** write the `.iso` to a USB stick (or attach it to a VM), boot it, type the
  disk name and `yes`. The machine reboots into rustmad. The stick itself is never offered.
- **Proxmox:** copy the `.qcow2` to the host, then
  `qm importdisk <vmid> rustmad-<ver>-freebsd-amd64.qcow2 <storage>`; use UEFI (OVMF), 4 GiB RAM
  or more (8 GiB with the local LLM), a disk of 16 GiB or more. The first boot grows the
  system to the whole disk.

The image is 12 GiB: a disk or USB stick of 12 GiB or more (16 GiB or more for real use).

The image has no debug symbols, tests, 32-bit libraries or documents of the base system, and
no compilers, and no headers or documents of the packages: of llvm19 only libLLVM stays (mesa needs it), of gcc14 only its run-time
libraries. The list is `images/freebsd/prune.txt`; the build stops if a program loses a
library. `pkg check` reports the removed files; `pkg upgrade` brings the packages back whole.

UEFI and legacy BIOS both boot.

## First boot

The installer starts on the screen. It asks for the language, the components and the LLM
(the local llama.cpp jail or the address of a server you have). Then it builds the jails
from the distribution in the image. This takes some minutes. A failure shows the end of the
log and asks `Run the installer again? [Y/n]`; a re-run reuses what is already made.

Before the installer, the first boot asks for your home node: it can find it on the local
network, pair with a code and copy the books, the index, maps, models and the wiki. See
[sync.md](sync.md).

### Answers file (no questions)

To install without questions (a machine without a keyboard, many machines), put a file
`rustmad-answers` into the EFI partition (the small FAT partition, readable on any computer)
before the first boot:

```
# rustmad answers
LANG=en
SERVICES=core,kiwix,sausagewiki,fetch,maps,mesh,llm,assistant
INDEX=disk
MESH_NODE_URL=http://meshtastic.local
PROVIDER_URL=local
```

| Key | Values |
|---|---|
| `LANG` | `en`, `ru`, `pl`, `de` |
| `SERVICES` | comma list of `core kiwix sausagewiki fetch maps mesh mqtt llm assistant` |
| `INDEX` | `disk` (the image has no Qdrant) |
| `MESH_NODE_URL` | the HTTP address of your Meshtastic node (only with `mesh`) |
| `PROVIDER_URL` | `local` (the llama.cpp jail) or an `http(s)://` URL of an OpenAI-compatible server |
| `SYNC_PEER`, `SYNC_CODE`, `SYNC_KINDS`, `SYNC_MESH_HELP` | take the data of your home node: see [sync.md](sync.md) |

Every line is checked before anything is made: an unknown key or a bad value stops the
installer with the line number. The file holds no secrets: each install makes its own tokens
and its own TLS certificate.

## Open rustmad

- On the machine with a display: Firefox opens rustmad full screen (kiosk). A machine without
  a graphics device (a VM) shows only the console.
- From other devices: `https://<machine address>/`, or `https://rustmad.home/` when your DNS
  points the name to the machine. The certificate is self-signed: accept it once, or import
  it from the core jail (`/usr/local/etc/nginx/tls/home.crt`).

## Add a model

The local LLM waits for models; nothing is downloaded. Status shows *waiting for a model*
until both folders have a `.gguf` file:

| Folder on the machine | Model |
|---|---|
| `/zroot/rustmad/llm/var/db/rustmad-llm/models/chat` | the chat model (e.g. a Qwen3 8B Q4 `.gguf`) |
| `/zroot/rustmad/llm/var/db/rustmad-llm/models/embed` | the embedding model (e.g. `nomic-embed-text` `.gguf`) |

Copy them with `scp` or a USB stick. The servers start by themselves when a file appears.

## Network and ports

- Jails live on an internal bridge `bridge1` (`10.77.0.0/24`); `dnsmasq` gives their
  addresses (the core with the proxy: `10.77.0.10`).
- From outside only ports **80** and **443** of the machine reach rustmad (pf forwards them to
  the proxy). The LAN cannot reach any jail directly.
- Jails reach the LAN and the internet through NAT on the real network interfaces (DHCP),
  when there is a network. Without one everything works offline.
- The assistant (ZeroClaw) answers only the core.

## What the image holds

- FreeBSD 15.2 (the official ZFS VM image), pf, dnsmasq, cage, Firefox, seatd.
- `/usr/local/share/rustmad/dist/`: prebuilt `rustmad-core`, `rustmad-fetch`, `rustmad-maps`,
  `rustmad-mesh`, `rustmad-sync`, `sausagewiki`, `zeroclaw`, `versatiles`, the map client assets, a pkg
  repository (kiwix-tools, nginx, mosquitto, llama-cpp, …), `base.txz` for the jails, and
  the rustmad source with the installer.
- No content: you add books, wikis and maps after the install (Library → *Add books*, Maps).

## Build it yourself

The GitHub workflow `.github/workflows/images.yml` builds, smoke-tests (two installs in QEMU
without network) and releases the image on a `v*` tag. On a FreeBSD 15 amd64 machine as root:

```sh
sh images/build.sh --os freebsd --arch amd64 --out images/out
```

The workflow builds the binaries on Linux, outside the FreeBSD VM: a cross build for
`x86_64-unknown-freebsd` with clang, lld and a sysroot unpacked from the FreeBSD `base.txz`.
To do the same on a Linux machine (needs `clang`, `llvm-ar`, `cmake`, `pkg-config`, curl):

```sh
rustup target add x86_64-unknown-freebsd
sh images/freebsd/bin.sh images/prebuilt
```

Then on the FreeBSD machine `RUSTMAD_DIST_BIN=images/prebuilt sh images/freebsd/dist.sh
images/out/dist` uses these binaries instead of building them.
