#!/bin/sh
# images/freebsd/image.sh <dist dir> <out dir> — the rustmad FreeBSD amd64 image (root, FreeBSD).
# The official ZFS VM image + the offline distribution + the host packages + the overlay:
#   <out>/rustmad-<ver>-freebsd-amd64.img.xz  (write to a USB stick or disk)
#   <out>/rustmad-<ver>-freebsd-amd64.qcow2   (virtual machines)
#   <out>/rustmad-<ver>-freebsd-amd64.sha256
# Env: RUSTMAD_VERSION (default: the core crate version), RUSTMAD_FREEBSD_RELEASE
# (15.2-RELEASE), RUSTMAD_FREEBSD_VM_IMAGE (a local .raw.xz instead of the download),
# RUSTMAD_IMAGE_MNT (/mnt/img), RUSTMAD_IMAGE_SIZE (12G: the raw disk),
# RUSTMAD_IMAGE_MAX_BYTES (2 GiB: the GitHub release limit).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
[ $# -eq 2 ] || { echo "usage: $0 <dist dir> <out dir>" >&2; exit 2; }
dist=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
[ "${RUSTMAD_IMAGE_NOROOT:-0}" = 1 ] || [ "$(id -u)" = 0 ] || { echo "image: run as root" >&2; exit 1; }
RELEASE=${RUSTMAD_FREEBSD_RELEASE:-15.2-RELEASE}
VER=${RUSTMAD_VERSION:-$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/crates/rustmad-core/Cargo.toml" | head -n 1)}
MNT=${RUSTMAD_IMAGE_MNT:-/mnt/img}
MAX=${RUSTMAD_IMAGE_MAX_BYTES:-2147483648}
POOL=rustmadimg
SIZE=${RUSTMAD_IMAGE_SIZE:-12G}
NAME=rustmad-$VER-freebsd-amd64
# The packages of the image host itself (the jails get theirs at install time).
HOST_PKGS=$(grep -v '^#' "$here/host-packages.txt" | grep -v '^$' | tr '\n' ' ')

work=$(mktemp -d)
md=""
imported=0
cleanup() {
    rc=$?
    if [ "$imported" = 1 ]; then
        zpool export "$POOL" || { echo "image: zpool export $POOL failed" >&2; rc=1; }
    fi
    [ -z "$md" ] || mdconfig -d -u "$md" || rc=1
    rm -rf "$work"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

echo "== base VM image $RELEASE"
vm=${RUSTMAD_FREEBSD_VM_IMAGE:-$work/vm.raw.xz}
if [ -z "${RUSTMAD_FREEBSD_VM_IMAGE:-}" ]; then
    fetch -o "$vm" "https://download.freebsd.org/releases/VM-IMAGES/$RELEASE/amd64/Latest/FreeBSD-$RELEASE-amd64-zfs.raw.xz"
fi
raw=$work/$NAME.img
xz -d -c "$vm" > "$raw"
# The official pool (~5 GB) has no room for the host packages and the distribution: grow the
# disk first, then the partition and the pool. The first boot grows them again to the disk.
truncate -s "$SIZE" "$raw"

echo "== attach and import"
md=$(mdconfig -a -t vnode -f "$raw")
# The pool is on the freebsd-zfs partition of the image, not on the whole disk.
zp=$(gpart show -p "$md" | awk '$4 == "freebsd-zfs" { print $3; exit }')
[ -n "$zp" ] || { echo "image: no freebsd-zfs partition on $md" >&2; exit 1; }
# The backup GPT header moves to the new end of the disk; the zfs partition is the last one.
gpart recover "$md"
gpart resize -i "${zp##*p}" -a 4k "$md"
# The build VM's own pool is also zroot: a temporary name for this import only (-t), the
# name on disk stays zroot.
zpool import -f -t -N -R "$MNT" -d "/dev/$zp" zroot "$POOL"
imported=1
zpool online -e "$POOL" "/dev/$zp"
# The desktop packages (llvm, firefox) are large and compress well: zstd for every new write.
# The official pool has no zstd feature: enable that one only (the FreeBSD 15 loader reads
# zstd); zpool upgrade would enable features the loader may not know.
zpool set feature@zstd_compress=enabled "$POOL"
zfs set compression=zstd "$POOL"
zfs mount "$POOL/ROOT/default"
zfs mount -a

echo "== distribution"
d=$MNT/usr/local/share/rustmad/dist
mkdir -p "$d/src"
# The host package repository only builds the image: the jails never install from it. It is
# never copied: a deleted file stays in the disk image as old blocks.
for e in "$dist"/* "$dist"/.[!.]*; do
    [ -e "$e" ] || continue
    [ "$(basename "$e")" = hostpkg ] || cp -R "$e" "$d/"
done
tar -xf "$dist/src.tar" -C "$d/src"
rm -f "$d/src.tar"

echo "== host packages (from the distribution repository)"
mkdir -p "$work/repos"
printf 'FreeBSD: { enabled: no }\nrustmad: { url: "file://%s/hostpkg", enabled: yes }\n' "$dist" > "$work/repos/rustmad.conf"
# shellcheck disable=SC2086 # one word per package
pkg -o REPOS_DIR="$work/repos" -o ABI=FreeBSD:15:amd64 -r "$MNT" install -y $HOST_PKGS
pkg -o REPOS_DIR="$work/repos" -o ABI=FreeBSD:15:amd64 -r "$MNT" clean -ay

sizes() {
    echo "== sizes ($1)"
    zfs list -o name,used,refer -r "$POOL" || true
    du -hd 3 "$MNT/usr" 2>/dev/null | sort -h | tail -n 25 || true
}
sizes "before the prune"

echo "== prune (prune.txt)"
grep -v '^#' "$here/prune.txt" | grep -v '^$' | while read -r kind name rest; do
    case $kind in
        path) rm -rf "${MNT:?}/$name" ;;
        pkg)
            # shellcheck disable=SC2086 # one word per package
            pkg -r "$MNT" delete -f -y $name $rest ;;
        libs)
            pkg -r "$MNT" query '%Fp' "$name" | while read -r f; do
                keep=0
                for p in $rest; do
                    case $(basename "$f") in "$p"*) keep=1 ;; esac
                done
                [ "$keep" = 1 ] || rm -f "$MNT$f"
            done ;;
        *) echo "image: prune.txt: unknown kind $kind" >&2; exit 1 ;;
    esac
done
# No program or library of the image may lose a library.
# The image never booted, so it has no ld-elf hints for /usr/local/lib yet: the check makes
# its own from the directories of rc.d/ldconfig and leaves none behind.
# shellcheck disable=SC2016 # runs in the image root
libcheck='h=/tmp/rustmad-ldd.hints
ldconfig -elf -f "$h" /lib /usr/lib /usr/lib/compat /usr/local/lib /usr/local/lib/compat/pkg $(cat /usr/local/libdata/ldconfig/* 2>/dev/null)
find /usr/local /usr/bin /usr/lib /lib -type f \( -name "*.so*" -o -perm -111 \) -print0 | LD_ELF_HINTS_PATH="$h" xargs -0 ldd 2>/dev/null
rm -f "$h"'
lddout=$(chroot "$MNT" /bin/sh -c "$libcheck" || true)
[ -n "$lddout" ] || { echo "image: ldd printed nothing in $MNT: the library check proves nothing" >&2; exit 1; }
# A program can load a private library from its own directory (firefox: libxul, libmozgtk):
# ldd does not find it through the hints, but it is there, so it is not lost.
missing=$(echo "$lddout" | awk -v root="$MNT" '
    /:$/ { f = $0; d = f; sub(/\/[^\/]*:$/, "", d) }
    /not found/ { if (system("test -e \"" root d "/" $1 "\"") != 0) print f " " $0 }')
if [ -n "$missing" ]; then
    echo "image: the prune removed a library that is still needed:" >&2
    echo "$missing" >&2
    exit 1
fi

echo "== package triggers"
# pkg -r defers the triggers (font, icon, MIME, GTK module caches) to the first boot, where
# rc.d/pkg_triggers runs them before rc.d/ldconfig: libglib is not found, the caches are never
# built (no fonts in the kiosk). Run them here, in the image root, with ld-elf hints made from
# the rc.d/ldconfig directories (rc makes them again at boot).
if [ -d "$MNT/var/db/pkg/triggers" ]; then
    mount -t devfs devfs "$MNT/dev"
    # shellcheck disable=SC2016 # runs in the image root
    chroot "$MNT" /bin/sh -c 'ldconfig -elf /lib /usr/lib /usr/lib/compat /usr/local/lib /usr/local/lib/compat/pkg $(cat /usr/local/libdata/ldconfig/* 2>/dev/null) && /usr/local/sbin/pkg triggers' && trc=0 || trc=$?
    umount "$MNT/dev"
    [ "$trc" = 0 ] || { echo "image: pkg triggers failed (code $trc)" >&2; exit 1; }
    if [ -n "$(ls "$MNT/var/db/pkg/triggers" 2>/dev/null)" ]; then
        echo "image: deferred package triggers are left in /var/db/pkg/triggers:" >&2
        ls "$MNT/var/db/pkg/triggers" >&2
        exit 1
    fi
fi
sizes "after the prune"

echo "== overlay"
cp -R "$here/overlay/." "$MNT/"
[ -z "${RUSTMAD_IMAGE_EXTRA_OVERLAY:-}" ] || cp -R "$RUSTMAD_IMAGE_EXTRA_OVERLAY/." "$MNT/"
# rc runs only executable scripts; git and copies can lose the x bit.
find "$MNT/usr/local/etc/rc.d" "$MNT/usr/local/libexec" -type f -name 'rustmad*' -exec chmod 755 {} +

echo "== check secrets"
# No token (64 hex) or private key may ship: each install makes its own.
secret='[0-9a-f]{64}|PRIVATE KEY'
found=""
for p in "$MNT/usr/local/etc" "$MNT/etc" "$MNT/root" "$MNT/boot/efi"; do
    [ -d "$p" ] || continue
    for f in $(grep -rElI "$secret" "$p" 2>/dev/null || true); do
        # FreeBSD's own freebsd-update.conf: its KeyPrint is the public key fingerprint of
        # the update server. Only that line is skipped.
        if [ "$f" = "$MNT/etc/freebsd-update.conf" ] &&
            ! grep -vE '^KeyPrint [0-9a-f]{64}$' "$f" | grep -qE "$secret"; then
            continue
        fi
        found="$found$f
"
    done
done
if [ -n "$found" ]; then
    echo "image: a secret in the image (token or private key):" >&2
    echo "$found" >&2
    exit 1
fi

echo "== zero the free space"
# Old blocks of deleted files and of the official image compress badly: zeros instead, so
# xz and qemu-img keep almost nothing of the free space.
# Without the tunable: the default pattern, which also compresses well.
sysctl vfs.zfs.initialize_value=0 || echo "image: zfs initialize writes its default pattern" >&2
zpool initialize -w "$POOL"

echo "== export"
zpool list "$POOL"
zpool export "$POOL"
imported=0
mdconfig -d -u "$md"
md=""

echo "== outputs"
xz -T0 -9 -c "$raw" > "$out/$NAME.img.xz"
qemu-img convert -c -f raw -O qcow2 "$raw" "$out/$NAME.qcow2"
too_big=0
for f in "$out/$NAME.img.xz" "$out/$NAME.qcow2"; do
    s=$(wc -c < "$f" | tr -d ' ')
    echo "$(basename "$f"): $s bytes"
    if [ "$s" -gt "$MAX" ]; then
        echo "image: $(basename "$f") is over the release limit ($MAX bytes)" >&2
        too_big=1
    fi
done
[ "$too_big" = 0 ] || exit 1
(cd "$out" && if command -v sha256 >/dev/null 2>&1; then sha256 -r "$NAME.img.xz" "$NAME.qcow2"; else sha256sum "$NAME.img.xz" "$NAME.qcow2"; fi) > "$out/$NAME.sha256"
echo "== done: $out"
