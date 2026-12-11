#!/bin/sh
# images/build.sh --os freebsd --arch amd64 [--out <dir>] — the rustmad OS image:
# the distribution (dist.sh), then the image (image.sh). Run on FreeBSD as root (CI).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
os="" arch="" out=$here/out
while [ $# -gt 0 ]; do
    case $1 in
        --os) os=${2:-}; shift 2 ;;
        --arch) arch=${2:-}; shift 2 ;;
        --out) out=${2:-}; shift 2 ;;
        *) echo "usage: $0 --os freebsd --arch amd64 [--out <dir>]" >&2; exit 2 ;;
    esac
done
case "$os/$arch" in
    freebsd/amd64) ;;
    *) echo "build: only --os freebsd --arch amd64 for now (not $os/$arch)" >&2; exit 2 ;;
esac
mkdir -p "$out"
sh "$here/freebsd/dist.sh" "$out/dist"
sh "$here/freebsd/image.sh" "$out/dist" "$out"
