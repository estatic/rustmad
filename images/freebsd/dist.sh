#!/bin/sh
# images/freebsd/dist.sh <out dir> — the offline distribution of the FreeBSD image
# (FreeBSD 15 amd64, network needed here, never in the image):
#   <out>/bin/       prebuilt binaries (rustmad-*, sausagewiki, zeroclaw, versatiles) and
#                    maps-assets.tar (the map client assets)
#   <out>/pkg/       a pkg repository with every package the templates install
#   <out>/hostpkg/   a pkg repository with the image host packages (image.sh only, not shipped)
#   <out>/base.txz   the FreeBSD base for the jails
#   <out>/src.tar    this repository (git archive HEAD): the installer and the templates
# images/freebsd/dist.sh --list | --host-list — only the jail or the host package list (any OS).
# Env: RUSTMAD_DIST_BIN — a dir with the 8 binaries built by bin.sh (CI builds them on Linux);
# without it dist.sh runs bin.sh here.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
RELEASE=${RUSTMAD_FREEBSD_RELEASE:-15.2-RELEASE}
BINS="rustmad-core rustmad-fetch rustmad-maps rustmad-mesh rustmad-sync versatiles sausagewiki zeroclaw"

# Every pkg_add argument of the templates and packages.txt, without build tools and
# services that the image does not carry (Qdrant: the image uses the disk index; Ollama:
# llama.cpp instead).
pkg_list() {
    {
        sed -n 's/.*pkg_add \([a-z0-9 ._-]*\).*/\1/p' "$repo"/deploy/*/freebsd/provision.sh | tr ' ' '\n'
        grep -v '^#' "$here/packages.txt"
    } | grep -v '^$' | grep -vx 'rust\|git\|ollama\|qdrant' | sort -u
}

host_list() { grep -v '^#' "$here/host-packages.txt" | grep -v '^$' | sort -u; }
case ${1:-} in
    --list) pkg_list; exit 0 ;;
    --host-list) host_list; exit 0 ;;
    "" | -*) echo "usage: $0 <out dir> | --list | --host-list" >&2; exit 2 ;;
esac
out=$1
[ "$(uname -s)" = FreeBSD ] || { echo "dist: run on FreeBSD" >&2; exit 1; }
mkdir -p "$out/bin" "$out/pkg" "$out/hostpkg"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

echo "== binaries"
if [ -n "${RUSTMAD_DIST_BIN:-}" ]; then
    for b in $BINS; do
        [ -f "$RUSTMAD_DIST_BIN/$b" ] || { echo "dist: no $b in $RUSTMAD_DIST_BIN" >&2; exit 1; }
        install -m 755 "$RUSTMAD_DIST_BIN/$b" "$out/bin/$b"
    done
else
    sh "$here/bin.sh" "$out/bin"
fi

echo "== check binaries"
# Built elsewhere: each one must load here (every library and symbol version found).
for b in $BINS; do
    l=$(ldd "$out/bin/$b" 2>&1) || true
    case $l in
        *"not found"*) echo "dist: $b: a library is missing:" >&2; echo "$l" >&2; exit 1 ;;
    esac
done
for b in versatiles sausagewiki zeroclaw; do
    "$out/bin/$b" --version >/dev/null || { echo "dist: $b does not run" >&2; exit 1; }
done

echo "== map client assets"
mkdir -p "$work/maps"
printf 'listen = "127.0.0.1:8096"\ndir = "%s"\n' "$work/maps" > "$work/maps.toml"
"$out/bin/rustmad-maps" fetch-assets "$work/maps.toml"
tar -cf "$out/bin/maps-assets.tar" -C "$work/maps" assets

echo "== packages"
# shellcheck disable=SC2046 # one word per package
pkg fetch -d -y -o "$out/pkg" $(pkg_list)
pkg repo "$out/pkg"
# shellcheck disable=SC2046 # one word per package
pkg fetch -d -y -o "$out/hostpkg" $(host_list)
pkg repo "$out/hostpkg"

echo "== base.txz $RELEASE"
fetch -o "$out/base.txz" "https://download.freebsd.org/releases/amd64/$RELEASE/base.txz"

echo "== source"
git -C "$repo" archive --format=tar -o "$out/src.tar" HEAD

echo "== sizes"
du -sh "$out/bin" "$out/pkg" "$out/hostpkg" "$out/base.txz" "$out/src.tar"
