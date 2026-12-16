#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# images/freebsd/image.sh with fake mdconfig, zpool, zfs, pkg, xz, qemu-img, fetch.
set -u
H=$(cd "$(dirname "$0")/../freebsd" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
mkdir -p "$T/bin" "$T/dist/bin" "$T/dist/pkg" "$T/dist/hostpkg"
fake() { n=$1; shift; printf '#!/bin/sh\n%s\n' "$*" > "$T/bin/$n"; chmod +x "$T/bin/$n"; }
L=$T/log
fake mdconfig 'echo "mdconfig $*" >> '"$L"'; case "$1" in -a) echo md9 ;; esac; exit 0'
# import: the official image has /etc/freebsd-update.conf with KeyPrint, a public key
# fingerprint of 64 hex digits.
fake zpool 'echo "zpool $*" >> '"$L"'; if [ "$1" = import ]; then mkdir -p "$RUSTMAD_IMAGE_MNT/usr/local/etc" "$RUSTMAD_IMAGE_MNT/etc"; printf "KeyPrint %s\nServerName update.FreeBSD.org\n" "$(cat '"$T"'/keyprint)" > "$RUSTMAD_IMAGE_MNT/etc/freebsd-update.conf"; [ -f '"$T"'/update-extra ] && cat '"$T"'/update-extra >> "$RUSTMAD_IMAGE_MNT/etc/freebsd-update.conf"; fi; exit 0'
# gpart show -p of the official ZFS VM image: the pool is on a partition, not on the disk.
fake gpart 'echo "gpart $*" >> '"$L"'; printf "%s\n" "=>  3  10485757  md9  GPT  (5.0G)" "  3  123  md9p1  freebsd-boot  (62K)" "  126  66584  md9p2  efi  (33M)" "  66710  2097152  md9p3  freebsd-swap  (1.0G)" "  2163862  8321898  md9p4  freebsd-zfs  (4.0G)"'
fake zfs 'echo "zfs $*" >> '"$L"'; exit 0'
fake pkg 'echo "pkg $*" >> '"$L"'; for a in "$@"; do case $a in REPOS_DIR=*) cat "${a#REPOS_DIR=}"/*.conf >> '"$L"' ;; esac; done; [ -f '"$T"'/pkg-fails ] && exit 1; exit 0'
fake xz 'echo "xz $*" >> '"$L"'; case " $* " in *" -d "*) echo raw ;; *) echo xz ;; esac'
fake qemu-img 'echo "qemu-img $*" >> '"$L"'; eval "o=\${$#}"; echo qcow > "$o"'
fake fetch 'echo "fetch $*" >> '"$L"'; exit 1'
fake truncate 'echo "truncate $*" >> '"$L"
fake sysctl 'echo "sysctl $*" >> '"$L"
echo vm > "$T/vm.raw.xz"
printf 'b%.0s' $(seq 64) > "$T/keyprint"
tar -cf "$T/dist/src.tar" -C "$H" dist.sh
: > "$T/dist/base.txz"
run() {
    rm -rf "${T:?}/mnt" "${T:?}/out"; : > "$L"
    PATH="$T/bin:$PATH" RUSTMAD_IMAGE_NOROOT=1 RUSTMAD_IMAGE_MNT="$T/mnt" \
        RUSTMAD_FREEBSD_VM_IMAGE="$T/vm.raw.xz" RUSTMAD_VERSION=0.9.0 env "$@" \
        sh "$H/image.sh" "$T/dist" "$T/out" >> "$L" 2>&1
}

run
check "build_exit" "$?" "0"
check "import_not_zroot" "$(grep -c '^zpool import .* zroot rustmadimg$' "$L") $(grep -c '^zpool import .*-t' "$L")" "1 1"
check "import_from_zfs_partition" "$(grep -c '^zpool import .*-d /dev/md9p4 ' "$L")" "1"
check "import_altroot" "$(grep -c "^zpool import .*-R $T/mnt" "$L")" "1"
check "root_dataset_mounted" "$(grep -c '^zfs mount rustmadimg/ROOT/default$' "$L")" "1"
check "dist_copied" "$([ -f "$T/mnt/usr/local/share/rustmad/dist/base.txz" ] && echo yes)" "yes"
check "src_unpacked" "$([ -f "$T/mnt/usr/local/share/rustmad/dist/src/dist.sh" ] && echo yes)" "yes"
check "overlay_copied" "$([ -f "$T/mnt/etc/pf.conf" ] && [ -f "$T/mnt/usr/local/etc/rc.d/rustmad_firstboot" ] && echo yes)" "yes"
check "host_pkgs_local_repo" "$(grep -c "^pkg .*-r $T/mnt install -y .*dnsmasq.*cage.*firefox.*seatd" "$L")" "1"
check "host_pkgs_offline_repo" "$(grep -c '^pkg -o REPOS_DIR=.* install ' "$L")" "1"
check "host_pkgs_from_hostpkg" "$(grep -c "url: \"file://$T/dist/hostpkg\"" "$L" | sed 's/^[1-9][0-9]*$/1/')" "1"
check "hostpkg_not_shipped" "$([ -e "$T/mnt/usr/local/share/rustmad/dist/hostpkg" ] && echo yes || echo no)" "no"
# Deleted files stay on the disk image as old blocks: the host repository is never written
# to the pool (an unreadable copy would fail the build).
if [ "$(id -u)" != 0 ]; then
    echo pkg > "$T/dist/hostpkg/big.pkg"; chmod 000 "$T/dist/hostpkg"
    run
    check "hostpkg_never_copied" "$?" "0"
    chmod 755 "$T/dist/hostpkg"
    run
fi
check "pkg_cache_cleaned" "$(awk -v m="$T/mnt" '$0 ~ "^pkg .*-r " m " install " { i = NR } $0 ~ "^pkg .*-r " m " clean -ay$" { c = NR } /^zpool export / { e = NR } END { print (i && c && e && i < c && c < e) ? "yes" : "no" }' "$L")" "yes"
# Free space is zeros: xz and qemu-img keep almost nothing of it.
check "free_space_zeroed" "$(awk '/^== check secrets/ { s = NR } /^sysctl vfs.zfs.initialize_value=0$/ { v = NR } /^zpool initialize -w rustmadimg$/ { z = NR } /^zpool export / { e = NR } END { print (s && v && z && e && s < v && v < z && z < e) ? "yes" : "no" }' "$L")" "yes"
check "jail_repo_shipped" "$([ -d "$T/mnt/usr/local/share/rustmad/dist/pkg" ] && echo yes || echo no)" "yes"
check "secret_check_before_export" "$(awk '/^== check secrets/ { c = NR } /^zpool export rustmadimg/ { e = NR } END { print (c && e && c < e) ? "yes" : "no" }' "$L")" "yes"
check "export_and_detach" "$(grep -c '^zpool export rustmadimg$' "$L") $(grep -c '^mdconfig -d -u md9$' "$L")" "1 1"
check "grown_12g" "$(grep -c '^truncate -s 12G ' "$L")" "1"
# The host packages do not fit in the official ~5 GB pool: grow the disk, the partition and
# the pool before anything is installed.
check "grown_before_import" "$(awk '/^truncate -s 12G / { t = NR } /^zpool import / { i = NR } END { print (t && i && t < i) ? "yes" : "no" }' "$L")" "yes"
check "partition_resized" "$(grep -c '^gpart recover md9$' "$L") $(grep -c '^gpart resize -i 4 .*md9$' "$L")" "1 1"
# Packages and libraries compress well: zstd on the pool before anything is written.
# The official pool has no zstd feature: enable that one feature only (not zpool upgrade).
check "zstd_feature_first" "$(awk '/^zpool set feature@zstd_compress=enabled rustmadimg$/ { f = NR } /^zfs set compression=zstd / { c = NR } END { print (f && c && f < c) ? "yes" : "no" }' "$L") $(grep -c '^zpool upgrade' "$L")" "yes 0"
check "pool_compressed" "$(awk '/^zpool import / { i = NR } /^zfs set compression=zstd rustmadimg$/ { c = NR } /^pkg / { p = NR } END { print (i && c && p && i < c && c < p) ? "yes" : "no" }' "$L")" "yes"
check "pool_expanded" "$(awk '/^zpool import / { i = NR } /^zpool online -e rustmadimg \/dev\/md9p4$/ { o = NR } /^pkg / { p = NR } END { print (i && o && p && i < o && o < p) ? "yes" : "no" }' "$L")" "yes"
check "outputs" "$(cd "$T/out" && printf '%s ' *)" "rustmad-0.9.0-freebsd-amd64.img.xz rustmad-0.9.0-freebsd-amd64.qcow2 rustmad-0.9.0-freebsd-amd64.sha256 "
check "sha_lists_both" "$(grep -c 'rustmad-0.9.0-freebsd-amd64\.\(img\.xz\|qcow2\)' "$T/out/rustmad-0.9.0-freebsd-amd64.sha256")" "2"

# A failing step: the pool is exported and the disk detached anyway.
: > "$T/pkg-fails"
run
check "fail_exit" "$?" "1"
check "fail_still_exports" "$(grep -c '^zpool export rustmadimg$' "$L") $(grep -c '^mdconfig -d -u md9$' "$L")" "1 1"
rm -f "$T/pkg-fails"

# A token in the image: stop before the outputs.
mkdir -p "$T/ovl/usr/local/etc"
printf 'token = "%s"\n' "$(printf 'a%.0s' $(seq 64))" > "$T/ovl/usr/local/etc/leak.toml"
run RUSTMAD_IMAGE_EXTRA_OVERLAY="$T/ovl"
check "secret_found_exit" "$?" "1"
check "secret_found_named" "$(grep -c 'leak.toml' "$L")" "1"
check "secret_no_outputs" "$([ -e "$T/out/rustmad-0.9.0-freebsd-amd64.img.xz" ] && echo yes || echo no)" "no"
check "secret_still_exports" "$(grep -c '^zpool export rustmadimg$' "$L")" "1"

# freebsd-update.conf: only its KeyPrint line is public; any other key there is still found.
printf 'Token %s\n' "$(printf 'c%.0s' $(seq 64))" > "$T/update-extra"
run
check "update_conf_other_key_found" "$? $(grep -c 'freebsd-update.conf' "$L")" "1 1"
rm -f "$T/update-extra"

# A release file over the limit (GitHub: 2 GiB).
run RUSTMAD_IMAGE_MAX_BYTES=2
check "too_big_exit" "$?" "1"
check "too_big_said" "$(grep -c 'over the release limit' "$L")" "2"
exit "$fail"
