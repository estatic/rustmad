#!/bin/sh
# images/freebsd/bin.sh <out dir> — the FreeBSD amd64 binaries of the image: rustmad-core,
# rustmad-fetch, rustmad-maps, rustmad-mesh, rustmad-sync, versatiles, sausagewiki, zeroclaw.
# On FreeBSD a native build. Elsewhere (Linux CI) a cross build for x86_64-unknown-freebsd with
# clang, lld and a sysroot unpacked from the FreeBSD base.txz; pkg-config looks in the sysroot,
# so the binaries link the base libraries (liblzma) as a native build does.
# Env: RUSTMAD_FREEBSD_RELEASE (15.2-RELEASE), RUSTMAD_FREEBSD_SYSROOT (an unpacked sysroot
# instead of the download), CARGO_TARGET_DIR (default: target/ of this repository).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
[ $# -eq 1 ] || { echo "usage: $0 <out dir>" >&2; exit 2; }
mkdir -p "$1"
out=$(cd "$1" && pwd)
RELEASE=${RUSTMAD_FREEBSD_RELEASE:-15.2-RELEASE}
ZEROCLAW_REV=6e83982340297d4682c5399792549ee9e2f275f0
SAUSAGEWIKI_REV=b034dcf61ab299f48b6dce4bad15745e31fc0bca
SAUSAGEWIKI_SHA=9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57
VERSATILES=5.16.0
TARGET=x86_64-unknown-freebsd
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# One target dir for every build: the CI caches it.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target}"

get() { if command -v fetch >/dev/null 2>&1; then fetch -q -o "$1" "$2"; else curl -sfL -o "$1" "$2"; fi; }
sha() { if command -v sha256 >/dev/null 2>&1; then sha256 -q "$1"; else sha256sum "$1" | cut -d ' ' -f 1; fi; }

if [ "$(uname -s)" = FreeBSD ]; then
    tgt="" rel=release
else
    tgt="--target $TARGET" rel=$TARGET/release
    sr=${RUSTMAD_FREEBSD_SYSROOT:-}
    if [ -z "$sr" ]; then
        echo "== sysroot $RELEASE"
        sr=$work/sysroot
        mkdir -p "$sr"
        get "$work/base.txz" "https://download.freebsd.org/releases/amd64/$RELEASE/base.txz"
        tar -xf "$work/base.txz" -C "$sr" ./lib ./usr/lib ./usr/include ./usr/libdata
    fi
    sr=$(cd "$sr" && pwd)
    cf="--target=$TARGET${RELEASE%-RELEASE} --sysroot=$sr"
    # clang -fuse-ld=lld needs ld.lld; without it, the wrapper that comes with the Rust toolchain.
    lf="-C link-arg=--target=$TARGET${RELEASE%-RELEASE} -C link-arg=--sysroot=$sr -C link-arg=-fuse-ld=lld"
    if ! command -v ld.lld >/dev/null 2>&1; then
        lf="$lf -C link-arg=-B$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/gcc-ld"
    fi
    export CC_x86_64_unknown_freebsd=clang CXX_x86_64_unknown_freebsd=clang++
    export AR_x86_64_unknown_freebsd=llvm-ar
    export CFLAGS_x86_64_unknown_freebsd="$cf" CXXFLAGS_x86_64_unknown_freebsd="$cf"
    export CARGO_TARGET_X86_64_UNKNOWN_FREEBSD_LINKER=clang
    export CARGO_TARGET_X86_64_UNKNOWN_FREEBSD_RUSTFLAGS="$lf"
    export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_SYSROOT_DIR="$sr" PKG_CONFIG_LIBDIR="$sr/usr/libdata/pkgconfig"
fi
bin=$CARGO_TARGET_DIR/$rel

echo "== rustmad"
# shellcheck disable=SC2086 # $tgt: empty or two words
(cd "$repo" && cargo build --release --locked $tgt -p rustmad-core -p rustmad-fetch -p rustmad-maps -p rustmad-mesh -p rustmad-sync)
for b in rustmad-core rustmad-fetch rustmad-maps rustmad-mesh rustmad-sync; do
    install -m 755 "$bin/$b" "$out/$b"
done

echo "== versatiles $VERSATILES"
# shellcheck disable=SC2086
cargo install --locked "versatiles@$VERSATILES" --root "$work/vt" $tgt
install -m 755 "$work/vt/bin/versatiles" "$out/versatiles"

echo "== sausagewiki $SAUSAGEWIKI_REV"
get "$work/sw.tar.gz" "https://github.com/maghoff/sausagewiki/archive/$SAUSAGEWIKI_REV.tar.gz"
[ "$(sha "$work/sw.tar.gz")" = "$SAUSAGEWIKI_SHA" ] || { echo "bin: sausagewiki sha256 mismatch" >&2; exit 1; }
mkdir -p "$work/sw"
tar -xf "$work/sw.tar.gz" -C "$work/sw" --strip-components 1
# shellcheck disable=SC2086
(cd "$work/sw" && cargo build --release --locked $tgt)
install -m 755 "$bin/sausagewiki" "$out/sausagewiki"

echo "== zeroclaw $ZEROCLAW_REV"
# The full commit id, fetched alone and checked: a short id or a branch could change.
git init -q "$work/zc"
git -C "$work/zc" fetch -q --depth 1 https://github.com/zeroclaw-labs/zeroclaw "$ZEROCLAW_REV"
git -C "$work/zc" checkout -q FETCH_HEAD
[ "$(git -C "$work/zc" rev-parse HEAD)" = "$ZEROCLAW_REV" ] || { echo "bin: zeroclaw commit mismatch" >&2; exit 1; }
# shellcheck disable=SC2086
(cd "$work/zc" && CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --locked $tgt --bin zeroclaw)
install -m 755 "$bin/zeroclaw" "$out/zeroclaw"
echo "== done: $out"
