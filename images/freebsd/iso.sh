#!/bin/sh
# images/freebsd/iso.sh <img.xz> <out dir> — the rustmad installer iso (FreeBSD):
# the official bootonly iso (small live system, UEFI and BIOS boot) + the rustmad image
# (/rustmad/<image>.img.xz: the full distribution) + /etc/rc.local that runs
# rustmad-write-disk.sh instead of bsdinstall. Output: <out>/<name>.iso and .iso.sha256.
# Env: RUSTMAD_FREEBSD_RELEASE (15.2-RELEASE), RUSTMAD_FREEBSD_BOOTONLY (a local iso instead of
# the download), RUSTMAD_IMAGE_MAX_BYTES (2 GiB: the GitHub release limit).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
[ $# -eq 2 ] || { echo "usage: $0 <img.xz> <out dir>" >&2; exit 2; }
img=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
[ -f "$img" ] || { echo "iso: no image $1" >&2; exit 2; }
mkdir -p "$2"
out=$(cd "$2" && pwd)
RELEASE=${RUSTMAD_FREEBSD_RELEASE:-15.2-RELEASE}
MAX=${RUSTMAD_IMAGE_MAX_BYTES:-2147483648}
name=$(basename "$img" .img.xz)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

bo=${RUSTMAD_FREEBSD_BOOTONLY:-$work/bootonly.iso}
if [ -z "${RUSTMAD_FREEBSD_BOOTONLY:-}" ]; then
    fetch -o "$bo" "https://download.freebsd.org/releases/ISO-IMAGES/${RELEASE%-RELEASE}/FreeBSD-$RELEASE-amd64-bootonly.iso"
fi
xorriso -indev "$bo" -outdev "$out/$name.iso" \
    -map "$img" "/rustmad/$name.img.xz" \
    -map "$here/iso/rc.local" /etc/rc.local \
    -map "$here/iso/rustmad-write-disk.sh" /usr/local/bin/rustmad-write-disk.sh \
    -boot_image any replay
s=$(wc -c < "$out/$name.iso" | tr -d ' ')
echo "$name.iso: $s bytes"
if [ "$s" -gt "$MAX" ]; then
    echo "iso: $name.iso is over the release limit ($MAX bytes)" >&2
    rm -f "$out/$name.iso"
    exit 1
fi
(cd "$out" && if command -v sha256 >/dev/null 2>&1; then sha256 -r "$name.iso"; else sha256sum "$name.iso"; fi) > "$out/$name.iso.sha256"
