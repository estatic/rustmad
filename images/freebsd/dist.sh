#!/bin/sh
# images/freebsd/dist.sh <out dir> — the offline distribution of the FreeBSD image
# (FreeBSD 15 amd64, network needed here, never in the image):
#   <out>/bin/       prebuilt binaries (rustmad-*, sausagewiki, zeroclaw, versatiles) and
#                    maps-assets.tar (the map client assets)
#   <out>/pkg/       a pkg repository with every package the templates install
#   <out>/base.txz   the FreeBSD base for the jails
#   <out>/src.tar    this repository (git archive HEAD): the installer and the templates
# images/freebsd/dist.sh --list — only the package list (any OS).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
RELEASE=${RUSTMAD_FREEBSD_RELEASE:-15.2-RELEASE}
ZEROCLAW_REV=6e83982340297d4682c5399792549ee9e2f275f0
SAUSAGEWIKI_REV=b034dcf61ab299f48b6dce4bad15745e31fc0bca
SAUSAGEWIKI_SHA=9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57
VERSATILES=5.16.0

# Every pkg_add argument of the templates and packages.txt, without build tools and
# services that the image does not carry (Qdrant: the image uses the disk index; Ollama:
# llama.cpp instead).
pkg_list() {
    {
        sed -n 's/.*pkg_add \([a-z0-9 ._-]*\).*/\1/p' "$repo"/deploy/*/freebsd/provision.sh | tr ' ' '\n'
        grep -v '^#' "$here/packages.txt"
    } | grep -v '^$' | grep -vx 'rust\|git\|ollama\|qdrant' | sort -u
}

case ${1:-} in
    --list) pkg_list; exit 0 ;;
    "" | -*) echo "usage: $0 <out dir> | --list" >&2; exit 2 ;;
esac
out=$1
[ "$(uname -s)" = FreeBSD ] || { echo "dist: run on FreeBSD" >&2; exit 1; }
mkdir -p "$out/bin" "$out/pkg"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

echo "== rustmad binaries"
(cd "$repo" && cargo build --release --locked -p rustmad-core -p rustmad-fetch -p rustmad-maps -p rustmad-mesh -p rustmad-sync)
for b in rustmad-core rustmad-fetch rustmad-maps rustmad-mesh rustmad-sync; do
    install -m 755 "$repo/target/release/$b" "$out/bin/$b"
done

echo "== versatiles $VERSATILES"
cargo install --locked "versatiles@$VERSATILES" --root "$work/vt"
install -m 755 "$work/vt/bin/versatiles" "$out/bin/versatiles"

echo "== sausagewiki $SAUSAGEWIKI_REV"
fetch -o "$work/sw.tar.gz" "https://github.com/maghoff/sausagewiki/archive/$SAUSAGEWIKI_REV.tar.gz"
[ "$(sha256 -q "$work/sw.tar.gz")" = "$SAUSAGEWIKI_SHA" ] || { echo "dist: sausagewiki sha256 mismatch" >&2; exit 1; }
mkdir -p "$work/sw"
tar -xf "$work/sw.tar.gz" -C "$work/sw" --strip-components 1
(cd "$work/sw" && cargo build --release)
install -m 755 "$work/sw/target/release/sausagewiki" "$out/bin/sausagewiki"

echo "== zeroclaw $ZEROCLAW_REV"
# The full commit id, fetched alone and checked: a short id or a branch could change.
git init -q "$work/zc"
git -C "$work/zc" fetch -q --depth 1 https://github.com/zeroclaw-labs/zeroclaw "$ZEROCLAW_REV"
git -C "$work/zc" checkout -q FETCH_HEAD
[ "$(git -C "$work/zc" rev-parse HEAD)" = "$ZEROCLAW_REV" ] || { echo "dist: zeroclaw commit mismatch" >&2; exit 1; }
(cd "$work/zc" && CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --locked --bin zeroclaw)
install -m 755 "$work/zc/target/release/zeroclaw" "$out/bin/zeroclaw"

echo "== map client assets"
mkdir -p "$work/maps"
printf 'listen = "127.0.0.1:8096"\ndir = "%s"\n' "$work/maps" > "$work/maps.toml"
"$out/bin/rustmad-maps" fetch-assets "$work/maps.toml"
tar -cf "$out/bin/maps-assets.tar" -C "$work/maps" assets

echo "== packages"
# shellcheck disable=SC2046 # one word per package
pkg fetch -d -y -o "$out/pkg" $(pkg_list)
pkg repo "$out/pkg"

echo "== base.txz $RELEASE"
fetch -o "$out/base.txz" "https://download.freebsd.org/releases/amd64/$RELEASE/base.txz"

echo "== source"
git -C "$repo" archive --format=tar -o "$out/src.tar" HEAD

echo "== sizes"
du -sh "$out/bin" "$out/pkg" "$out/base.txz" "$out/src.tar"
