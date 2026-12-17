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
# The boot images of the official iso are hidden (no files in it): the iso is made again from its
# files, as release/amd64/mkisoimages.sh makes it.
root=$work/root
mkdir -p "$root"
tar -xf "$bo" -C "$root"
# The live system mounts its root by the iso label: keep the label of the bootonly iso.
label=$(awk '$2 == "/" && $1 ~ "^/dev/iso9660/" { sub("^/dev/iso9660/", "", $1); print $1; exit }' "$root/etc/fstab" 2>/dev/null || true)
[ -n "$label" ] || { echo "iso: no iso9660 root label in the /etc/fstab of $bo" >&2; exit 1; }
for f in cdboot pmbr isoboot loader.efi; do
    [ -f "$root/boot/$f" ] || { echo "iso: $bo has no /boot/$f" >&2; exit 1; }
done
mkdir -p "$root/rustmad" "$root/usr/local/bin"
ln "$img" "$root/rustmad/$name.img.xz" 2>/dev/null || cp "$img" "$root/rustmad/$name.img.xz"
cp "$here/iso/rc.local" "$root/etc/rc.local"
cp "$here/iso/rustmad-write-disk.sh" "$root/usr/local/bin/rustmad-write-disk.sh"
chmod 755 "$root/usr/local/bin/rustmad-write-disk.sh"

# The EFI boot image: a FAT file system with the loader (tools/boot/install-boot.sh make_esp_file).
mkdir -p "$work/esp/EFI/BOOT"
cp "$root/boot/loader.efi" "$work/esp/EFI/BOOT/bootx64.efi"
[ ! -f "$root/boot/loader_ia32.efi" ] || cp "$root/boot/loader_ia32.efi" "$work/esp/EFI/BOOT/bootia32.efi"
makefs -t msdos -o fat_type=12 -o sectors_per_cluster=1 -o volume_label=EFISYS -s 2048k "$work/efiboot.img" "$work/esp"

makefs -t cd9660 -o rockridge -o label="$label" -o publisher=rustmad \
    -o "bootimage=i386;$root/boot/cdboot" -o no-emul-boot \
    -o "bootimage=i386;$work/efiboot.img" -o no-emul-boot -o platformid=efi \
    "$out/$name.iso" "$root"

# USB sticks boot from the hybrid GPT in the system area: the EFI partition points at the EFI
# boot image inside the iso.
espparam=
for entry in $(etdump --format shell "$out/$name.iso"); do
    et_platform=; et_lba=; et_sectors=
    eval "$entry"
    if [ "$et_platform" = efi ]; then
        espparam="efi::$((et_sectors * 512)):$((et_lba * 2048))"
        break
    fi
done
[ -n "$espparam" ] || { echo "iso: $name.iso has no EFI boot image" >&2; exit 1; }
mkimg -s gpt --capacity "$(wc -c < "$out/$name.iso" | tr -d ' ')" \
    -b "$root/boot/pmbr" -p "freebsd-boot:=$root/boot/isoboot" -p "$espparam" \
    -o "$work/hybrid.img"
dd if="$work/hybrid.img" of="$out/$name.iso" bs=32k count=1 conv=notrunc
s=$(wc -c < "$out/$name.iso" | tr -d ' ')
echo "$name.iso: $s bytes"
if [ "$s" -gt "$MAX" ]; then
    echo "iso: $name.iso is over the release limit ($MAX bytes)" >&2
    rm -f "$out/$name.iso"
    exit 1
fi
(cd "$out" && if command -v sha256 >/dev/null 2>&1; then sha256 -r "$name.iso"; else sha256sum "$name.iso"; fi) > "$out/$name.iso.sha256"
