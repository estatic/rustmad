#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# The installer iso: rustmad-write-disk.sh (fakes geom, mount, glabel, dd, xz, gpart, reboot)
# and iso.sh (fake tar, makefs, etdump, mkimg, dd, fetch).
set -u
H=$(cd "$(dirname "$0")/../freebsd" && pwd)
W=$H/iso/rustmad-write-disk.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
mkdir -p "$T/bin"
fake() { n=$1; shift; printf '#!/bin/sh\n%s\n' "$*" > "$T/bin/$n"; chmod +x "$T/bin/$n"; }
L=$T/log
fake geom 'printf "Geom name: ada0\nProviders:\n1. Name: ada0\n   Mediasize: 256060514304 (238G)\n   descr: Samsung SSD\n\nGeom name: da0\nProviders:\n1. Name: da0\n   Mediasize: 15518924800 (14G)\n   descr: USB Stick\n\nGeom name: cd0\nProviders:\n1. Name: cd0\n   Mediasize: 400000000 (381M)\n   descr: QEMU DVD\n"'
# The live system runs from the USB stick da0 (the iso written to it).
fake mount 'echo "/dev/iso9660/FREEBSD_RUSTMAD / cd9660 ro 0 0"'
fake glabel 'echo "iso9660/FREEBSD_RUSTMAD     N/A  da0"'
fake dd 'echo "dd $*" >> '"$L"'; cat > /dev/null'
fake xz 'echo "xz $*" >> '"$L"'; echo data'
fake gpart 'echo "gpart $*" >> '"$L"
fake reboot 'echo "reboot" >> '"$L"
fake sync ':'
echo img > "$T/rustmad-0.9.0-freebsd-amd64.img.xz"
wd() { rm -f "$L"; printf '%b' "$1" | PATH="$T/bin:$PATH" RUSTMAD_WRITE_IMAGE="$T/rustmad-0.9.0-freebsd-amd64.img.xz" sh "$W" > "$T/out" 2>&1; }

wd 'ada0\nno\n'
check "lists_internal_disk" "$(grep -c 'ada0.*238G.*Samsung SSD' "$T/out")" "1"
check "boot_medium_not_offered" "$(grep -cw 'da0' "$T/out")" "0"
check "cd_not_offered" "$(grep -c 'cd0' "$T/out")" "0"
check "no_writes_nothing" "$(cat "$L" 2>/dev/null | grep -c '^dd')" "0"

wd 'da0\nyes\n'
check "boot_medium_refused" "$(cat "$L" 2>/dev/null | grep -c '^dd') $(grep -c 'not a disk you can choose' "$T/out")" "0 1"

wd 'ada0\nyes\n'
check "yes_writes" "$(grep -c '^dd of=/dev/ada0 bs=1m' "$L")" "1"
check "decompress" "$(grep -c "^xz -dc $T/rustmad-0.9.0-freebsd-amd64.img.xz" "$L")" "1"
check "recover_then_reboot" "$(grep -n 'gpart recover ada0\|reboot' "$L" | cut -d: -f2 | tr '\n' ' ')" "gpart recover ada0 reboot "

# iso.sh: the bootonly iso is unpacked, the image and the start script are added, and the iso is
# made again as FreeBSD makes it (release/amd64/mkisoimages.sh): makefs with the BIOS and EFI boot
# images, then the hybrid GPT in the system area for USB sticks.
fake tar 'echo "tar $*" >> '"$L"'; while [ $# -gt 0 ]; do [ "$1" = -C ] && d=$2; shift; done; mkdir -p "$d/etc" "$d/boot"; [ -f '"$T"'/no-label ] || echo "/dev/iso9660/15_2_RELEASE_AMD64_BO / cd9660 ro 0 0" > "$d/etc/fstab"; echo efi > "$d/boot/loader.efi"; for f in cdboot pmbr isoboot; do echo $f > "$d/boot/$f"; done'
fake makefs 'echo "makefs $*" >> '"$L"'; for a; do o=$p; p=$a; done; (cd "$p" && find . -type f | sort | sed "s|^|tree |") >> '"$L"'; echo made > "$o"'
fake etdump 'echo "etdump $*" >> '"$L"'; echo "et_platform=default;et_system=i386;et_lba=50;et_sectors=4"; echo "et_platform=efi;et_system=i386;et_lba=100;et_sectors=4096"'
fake mkimg 'echo "mkimg $*" >> '"$L"'; while [ $# -gt 0 ]; do [ "$1" = -o ] && echo gpt > "$2"; shift; done'
fake fetch 'echo "fetch $*" >> '"$L"'; exit 1'
echo bo > "$T/bootonly.iso"
iso() { rm -rf "$T/out-iso" "$L"; PATH="$T/bin:$PATH" RUSTMAD_FREEBSD_BOOTONLY="$T/bootonly.iso" env "$@" sh "$H/iso.sh" "$T/rustmad-0.9.0-freebsd-amd64.img.xz" "$T/out-iso" < /dev/null > "$T/out" 2>&1; }
iso
check "iso_exit" "$?" "0"
check "iso_unpacks_bootonly" "$(grep -c "^tar -xf $T/bootonly.iso -C " "$L")" "1"
check "iso_esp_has_loader" "$(grep -c '^makefs -t msdos .*-s 2048k ' "$L") $(grep -c '^tree ./EFI/BOOT/bootx64.efi$' "$L")" "1 1"
check "iso_keeps_label" "$(grep -c '^makefs -t cd9660 .*-o label=15_2_RELEASE_AMD64_BO ' "$L")" "1"
check "iso_bios_boot" "$(grep -c '^makefs -t cd9660 .*-o bootimage=i386;.*/boot/cdboot -o no-emul-boot ' "$L")" "1"
check "iso_efi_boot" "$(grep -c '^makefs -t cd9660 .*-o bootimage=i386;.*/efiboot.img -o no-emul-boot -o platformid=efi ' "$L")" "1"
check "iso_adds_image" "$(grep -c '^tree ./rustmad/rustmad-0.9.0-freebsd-amd64.img.xz$' "$L")" "1"
check "iso_adds_rc_local" "$(grep -c '^tree ./etc/rc.local$' "$L")" "1"
check "iso_adds_writer" "$(grep -c '^tree ./usr/local/bin/rustmad-write-disk.sh$' "$L")" "1"
check "iso_hybrid_gpt" "$(grep -c '^mkimg -s gpt .*-b .*/boot/pmbr -p freebsd-boot:=.*/boot/isoboot -p efi::2097152:204800 ' "$L")" "1"
check "iso_system_area" "$(grep -c "^dd if=.* of=$T/out-iso/rustmad-0.9.0-freebsd-amd64.iso bs=32k count=1 conv=notrunc$" "$L")" "1"
check "iso_order" "$(awk '/^makefs -t cd9660/ { m = NR } /^etdump/ { e = NR } /^mkimg/ { k = NR } /^dd if=/ { d = NR } END { print (m && e && k && d && m < e && e < k && k < d) ? "yes" : "no" }' "$L")" "yes"
check "iso_outputs" "$(cd "$T/out-iso" && printf '%s ' *)" "rustmad-0.9.0-freebsd-amd64.iso rustmad-0.9.0-freebsd-amd64.iso.sha256 "
: > "$T/no-label"
iso
check "iso_no_label_exit" "$? $(grep -c 'no iso9660 root label' "$T/out")" "1 1"
rm -f "$T/no-label"
iso RUSTMAD_IMAGE_MAX_BYTES=2
check "iso_too_big_exit" "$?" "1"
check "iso_too_big_said" "$(grep -c 'over the release limit' "$T/out")" "1"
exit "$fail"
