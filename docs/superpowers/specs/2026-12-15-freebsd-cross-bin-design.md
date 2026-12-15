# FreeBSD binaries built on Linux — design

## Why

The OS images workflow builds everything inside a FreeBSD VM (QEMU on a Linux runner). The
Rust builds (5 rustmad binaries, versatiles, sausagewiki, zeroclaw) are the slowest part there,
and every failure costs a full VM run. A spike (2026-12-15) cross-built all 8 programs on Linux
for `x86_64-unknown-freebsd` with clang, lld and a sysroot from the FreeBSD 15.2 `base.txz`; every
binary needs only base-system libraries.

## Goals

- Build the 8 binaries on the Linux runner, outside the VM, with a cargo cache.
- The VM only fetches the package repository and builds the image and the iso; no Rust in it.
- Ship the binaries as a release asset `rustmad-<ver>-freebsd-amd64-bin.tar.xz` (the installer
  takes them through `RUSTMAD_PREBUILT_DIR`).

## Non-goals

- Building the image itself on Linux (needs `pkg`, `mdconfig`, `zpool`: stays in the VM).
- Other architectures.

## Approaches

1. **clang + lld + sysroot from `base.txz` (chosen).** Exact FreeBSD 15.2 libc, no Docker,
   proven by the spike. `pkg-config` points into the sysroot so `lzma-sys` links the base
   `liblzma`, as on a native build.
2. `cross` (cross-rs Docker images): older FreeBSD sysroot, Docker in CI, less control.
3. `cargo-zigbuild`: FreeBSD libc support in zig is new; not tried.

## Design

- `images/freebsd/bin.sh <out dir>`: builds the 8 binaries into `<out dir>`. On FreeBSD a native
  build; elsewhere a cross build: it fetches `base.txz` (`RUSTMAD_FREEBSD_RELEASE`, 15.2-RELEASE)
  unless `RUSTMAD_FREEBSD_SYSROOT` names an unpacked one, and sets the `CC_`, `CFLAGS_`, `AR_`,
  `CARGO_TARGET_X86_64_UNKNOWN_FREEBSD_*` and `PKG_CONFIG_*` variables. When `ld.lld` is not in
  `PATH` it uses the `ld.lld` wrapper of the Rust toolchain. The pinned revisions of zeroclaw,
  sausagewiki and versatiles move here from `dist.sh`.
- `dist.sh`: with `RUSTMAD_DIST_BIN=<dir>` it copies the binaries from there; without it it runs
  `bin.sh` (a local FreeBSD build keeps working). Then it checks each binary on FreeBSD: `ldd`
  reports no missing library; zeroclaw, sausagewiki and versatiles answer `--version`.
- Workflow: a job `freebsd-bin` (ubuntu) installs clang, lld, llvm, adds the Rust target, caches
  cargo, runs `bin.sh`, packs the tar.xz and uploads it as an artifact. The image job needs it,
  unpacks it into the checkout, drops `rust` from the VM packages and passes `RUSTMAD_DIST_BIN`.
  On a tag the tar.xz is uploaded with the other release files.
- Docs: `docs/images.md` lists the new release file and the Linux build of the binaries.

## Left to the builder

The cargo cache key, job names, and the exact form of the `ldd` check.
