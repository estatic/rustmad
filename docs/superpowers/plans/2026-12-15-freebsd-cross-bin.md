# FreeBSD binaries built on Linux — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build the 8 FreeBSD binaries on the Linux runner and keep only packages, image and iso in the FreeBSD VM.

**Architecture:** `images/freebsd/bin.sh` builds natively on FreeBSD or cross on Linux (clang, lld, sysroot from `base.txz`); `dist.sh` takes prebuilt binaries from `RUSTMAD_DIST_BIN`; the workflow gets a Linux job whose tar.xz feeds the VM job and the release.

**Tech Stack:** POSIX sh, cargo, clang/lld, GitHub Actions, vmactions/freebsd-vm.

**Spec:** `docs/superpowers/specs/2026-12-15-freebsd-cross-bin-design.md`

## Global Constraints

- Target `x86_64-unknown-freebsd`, clang target `x86_64-unknown-freebsd15.2`, default release `15.2-RELEASE`.
- Pins unchanged: zeroclaw `6e83982340297d4682c5399792549ee9e2f275f0`, sausagewiki `b034dcf61ab299f48b6dce4bad15745e31fc0bca` (sha256 `9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57`), versatiles `5.16.0`.
- Binaries: rustmad-core, rustmad-fetch, rustmad-maps, rustmad-mesh, rustmad-sync, versatiles, sausagewiki, zeroclaw.
- Release asset: `rustmad-<ver>-freebsd-amd64-bin.tar.xz`, files at the top level.
- Scripts pass `shellcheck -s sh`; tests are sh scripts in `images/tests/` with fake programs.

## Review Focus

- `bin.sh` on Linux without `ld.lld` in PATH: uses the toolchain's `gcc-ld/ld.lld`.
- `RUSTMAD_DIST_BIN` missing one of the 8 binaries: `dist.sh` stops with its name.
- A binary with a missing library on FreeBSD: `dist.sh` stops before the image.
- The sausagewiki tarball with a wrong sha256: `bin.sh` stops (sha256sum on Linux, sha256 on FreeBSD).

---

### Task 1: `images/freebsd/bin.sh`

**Files:** Create `images/freebsd/bin.sh`, `images/tests/freebsd-bin.sh`.

- [ ] Test (fakes: `uname`, `cargo`, `git`, `curl`, `fetch`, `tar`, `sha256sum`, `sha256`, `clang`, `rustc`):
  `cross_target` (every cargo call has `--target x86_64-unknown-freebsd` when uname says Linux),
  `cross_env` (cargo sees `PKG_CONFIG_SYSROOT_DIR`, `CARGO_TARGET_X86_64_UNKNOWN_FREEBSD_LINKER=clang`,
  `CFLAGS_x86_64_unknown_freebsd` with `--target=x86_64-unknown-freebsd15.2`),
  `zeroclaw_pin`, `versatiles_pin`, `all_eight` (8 executables in the out dir),
  `native_no_target` (uname FreeBSD: no `--target`), `sha_mismatch_fails` (exit not 0).
- [ ] Run: `sh images/tests/freebsd-bin.sh` — FAIL (no bin.sh).
- [ ] Write `bin.sh <out dir>` as in the spec; `RUSTMAD_FREEBSD_SYSROOT` skips the download.
- [ ] Run the test — PASS; shellcheck.
- [ ] Commit `images: bin.sh builds the FreeBSD binaries, cross on Linux`.

### Task 2: `dist.sh` takes prebuilt binaries

**Files:** Modify `images/freebsd/dist.sh`, `images/tests/freebsd-dist.sh`.

- [ ] Test (fake `uname` FreeBSD, `pkg`, `fetch`, `git`, `ldd`, `cargo`; fake binaries that answer `--version`, `rustmad-maps` creates `assets`):
  `prebuilt_copied`, `no_cargo_with_prebuilt`, `missing_binary_fails` (names it),
  `ldd_not_found_fails`.
- [ ] Run — FAIL.
- [ ] Change `dist.sh`: pins and cargo builds go to `bin.sh`; `RUSTMAD_DIST_BIN` copy; check loop.
- [ ] Run — PASS; all `images/tests/*.sh`; shellcheck.
- [ ] Commit `images: dist.sh takes prebuilt binaries and checks them`.

### Task 3: workflow and docs

**Files:** Modify `.github/workflows/images.yml`, `docs/images.md`.

- [ ] Job `freebsd-bin`: apt `clang lld llvm cmake pkg-config`, `rustup target add x86_64-unknown-freebsd`,
  `actions/cache` for `~/.cargo/registry`, `~/.cargo/git`, `target`; `sh images/freebsd/bin.sh images/prebuilt`;
  tar.xz; upload artifact `freebsd-amd64-bin`.
- [ ] Image job: `needs: freebsd-bin`, download the artifact into `images/out`, unpack into `images/prebuilt`,
  VM packages without `rust`, `RUSTMAD_DIST_BIN=images/prebuilt` for `dist.sh`, remove `images/prebuilt` before copyback ends.
- [ ] `docs/images.md`: the new release file; building the binaries on Linux.
- [ ] Check: `actionlint` if present, else a YAML parse; commit `ci(images): build the FreeBSD binaries on Linux`.
