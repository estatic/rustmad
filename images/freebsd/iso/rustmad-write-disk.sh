#!/bin/sh
# rustmad-write-disk.sh — the installer iso: writes the rustmad image to a disk of this
# machine, then reboots into it (its first boot runs the rustmad installer). The boot medium
# (the iso, or the USB stick it was written to) and CD drives are never offered.
# Env (tests): RUSTMAD_WRITE_IMAGE (default: the one /rustmad/*.img.xz).
set -u
img=${RUSTMAD_WRITE_IMAGE:-}
if [ -z "$img" ]; then
    for f in /rustmad/*.img.xz; do img=$f; done
fi
[ -f "$img" ] || { echo "rustmad: no image on this medium" >&2; exit 1; }

# The boot medium: the provider under the root file system's label.
rootdev=$(mount -p | awk '$2 == "/" { print $1; exit }')
boot=$(glabel status 2>/dev/null | awk -v l="${rootdev#/dev/}" '$1 == l { print $3; exit }')
[ -n "$boot" ] || boot=${rootdev#/dev/}
boot=$(printf '%s' "$boot" | sed 's/[ps][0-9][a-z0-9]*$//')

disks=$(geom disk list | awk '
    /^Geom name:/ { if (n != "") print n "|" s "|" d; n = $3; s = ""; d = "" }
    /Mediasize:/ { s = $3 }
    /descr:/ { sub(/^[ \t]*descr:[ \t]*/, ""); d = $0 }
    END { if (n != "") print n "|" s "|" d }' |
    awk -F'|' -v b="$boot" '$1 != b && $1 !~ /^cd/')

echo "rustmad installer: write the rustmad system to a disk of this machine."
echo "EVERYTHING ON THE DISK YOU CHOOSE IS ERASED."
echo
echo "Disks:"
printf '%s\n' "$disks" | awk -F'|' 'NF { printf "  %-8s %-8s %s\n", $1, $2, $3 }'
echo
printf 'Disk to write to (name, e.g. ada0): '
read -r disk || exit 1
case "|$(printf '%s\n' "$disks" | cut -d'|' -f1 | tr '\n' '|')" in
    *"|$disk|"*) ;;
    *) echo "rustmad: $disk is not a disk you can choose. Nothing written."; exit 1 ;;
esac
printf 'Erase %s and write rustmad? Type yes: ' "$disk"
read -r ok || exit 1
[ "$ok" = yes ] || { echo "rustmad: nothing written."; exit 1; }

echo "rustmad: writing $img to /dev/$disk (some minutes)..."
xz -dc "$img" | dd of="/dev/$disk" bs=1m || { echo "rustmad: writing failed." >&2; exit 1; }
sync
# The image is smaller than the disk: move the backup GPT header to the disk end.
gpart recover "$disk" || true
echo "rustmad: done. Remove the installer medium; the machine reboots."
sleep 5 2>/dev/null || true
reboot
