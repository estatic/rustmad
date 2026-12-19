#!/bin/sh
# images/smoke-freebsd.sh <img.xz> — boot the FreeBSD image twice in QEMU (no outside network)
# with an answers file, wait for the first-boot install, check rustmad over https. Then a
# migration: VM 3 (the home node, with sync, a small ZIM and a tiny model) and VM 4 (a new
# node that pairs with VM 3 at first boot and takes both). VM 4 reaches VM 3 only through
# a guestfwd to VM 3's forwarded port (restrict=on stays).
# Needs: qemu-system-x86_64 (KVM), OVMF, mtools, curl, openssl, sfdisk, xz, nc. Prints SMOKE OK.
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <img.xz>" >&2; exit 2; }
img=$1
OVMF=${OVMF:-/usr/share/ovmf/OVMF.fd}  # Arch: /usr/share/edk2/x64/OVMF.4m.fd
WAIT=${SMOKE_WAIT_SECS:-2400}
# Per VM. VMs 1 and 2 run one after the other; VMs 3 and 4 run together, so a hosted runner
# (4 vCPU, 16 GB) needs less than the default: CI sets SMOKE_MEM.
MEM=${SMOKE_MEM:-6G}
SMP=${SMOKE_SMP:-2}
work=$(mktemp -d)
pids=""
# SMOKE_LOG_DIR: the serial logs of the VMs are kept there (CI uploads them on failure).
cleanup() {
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    if [ -n "${SMOKE_LOG_DIR:-}" ]; then
        mkdir -p "$SMOKE_LOG_DIR" && cp "$work"/serial*.log "$SMOKE_LOG_DIR/" 2>/dev/null || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT

cat > "$work/answers" <<A
LANG=en
SERVICES=core,kiwix,sausagewiki,fetch,maps,mesh,mqtt,llm,assistant
INDEX=disk
MESH_NODE_URL=http://10.77.0.250
SMOKE=1
A

# prepare <n> [answers] [extra folder] — disk copy n with the answers file (default
# $work/answers) in its EFI partition, and the folder as rustmad-smoke/ next to it.
prepare() {
    d=$work/disk$1.raw
    xz -dc "$img" > "$d"
    truncate -s 16G "$d"
    start=$(sfdisk -d "$d" | awk -F'[=,]' '/C12A7328-F81F-11D2-BA4B-00A0C93EC93B/ { gsub(/ /, "", $2); print $2; exit }')
    [ -n "$start" ] || { echo "smoke: no EFI partition in the image" >&2; exit 1; }
    mcopy -o -i "$d@@$((start * 512))" "${2:-$work/answers}" ::/rustmad-answers
    [ -z "${3:-}" ] || mcopy -s -o -i "$d@@$((start * 512))" "$3" ::/rustmad-smoke
}

# boot <n> <https port> [guestfwd] — guestfwd: <guest address:port>-cmd:<program>; QEMU starts
# the program for each connection (a chardev target would carry one connection only).
boot() {
    fwd=""
    [ -z "${3:-}" ] || fwd=",guestfwd=tcp:$3"
    # nice: the guests must not starve the host (a CI runner loses its server when they do).
    nice -n 10 qemu-system-x86_64 -enable-kvm -m "$MEM" -smp "$SMP" -bios "$OVMF" \
        -drive "file=$work/disk$1.raw,format=raw,if=virtio" \
        -nic "user,model=virtio-net-pci,restrict=on,hostfwd=tcp:127.0.0.1:$2-:443$fwd" \
        -display none -serial "file:$work/serial$1.log" &
    pids="$pids $!"
}

# stop <n> — power off VM n (its qemu is the n-th pid).
stop() {
    p=$(echo "$pids" | awk -v n="$1" '{ print $n }')
    kill "$p" 2>/dev/null || true
}

# wait_done <n> — the install result on the serial console.
wait_done() {
    t=0
    while [ "$t" -lt "$WAIT" ]; do
        if grep -q 'RUSTMAD-INSTALL-DONE' "$work/serial$1.log" 2>/dev/null; then return 0; fi
        if grep -q 'RUSTMAD-INSTALL-FAILED' "$work/serial$1.log" 2>/dev/null; then break; fi
        sleep 10
        t=$((t + 10))
    done
    echo "smoke: VM $1: no RUSTMAD-INSTALL-DONE (after $t s)" >&2
    tail -n 80 "$work/serial$1.log" >&2 || true
    exit 1
}

# check <n> <port> — https answers, the token works, Status waits for a model.
check() {
    tok=$(sed -n 's/.*RUSTMAD-SMOKE-TOKEN=\([0-9a-f]*\).*/\1/p' "$work/serial$1.log" | tr -d '\r' | head -n 1)
    [ -n "$tok" ] || { echo "smoke: VM $1: no token on the console" >&2; exit 1; }
    u=https://rustmad.home:$2
    r="--resolve rustmad.home:$2:127.0.0.1"
    # shellcheck disable=SC2086 # $r is two words
    code=$(curl -sk $r -o /dev/null -w '%{http_code}' "$u/")
    [ "$code" = 200 ] || { echo "smoke: VM $1: / answered $code" >&2; exit 1; }
    # shellcheck disable=SC2086
    code=$(curl -sk $r -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $tok" "$u/ops/zim/sources")
    [ "$code" = 200 ] || { echo "smoke: VM $1: /ops/zim/sources answered $code" >&2; exit 1; }
    # shellcheck disable=SC2086
    curl -sk $r -H "Authorization: Bearer $tok" "$u/ops/services" | grep -qi 'waiting for a model' ||
        { echo "smoke: VM $1: Status does not say waiting for a model" >&2; exit 1; }
    echo "$tok" > "$work/token$1"
    openssl s_client -connect "127.0.0.1:$2" -servername rustmad.home < /dev/null 2>/dev/null |
        openssl x509 -noout -fingerprint -sha256 > "$work/fp$1"
    echo "smoke: VM $1 OK"
}

# VMs 1 and 2 one after the other: two parallel installs need twice the memory.
prepare 1
boot 1 8443
wait_done 1
check 1 8443
stop 1
rm -f "$work/disk1.raw"
prepare 2
boot 2 8444
wait_done 2
check 2 8444
stop 2
rm -f "$work/disk2.raw"
# Each install makes its own secrets.
[ "$(cat "$work/token1")" != "$(cat "$work/token2")" ] || { echo "smoke: both installs have the same token" >&2; exit 1; }
[ "$(cat "$work/fp1")" != "$(cat "$work/fp2")" ] || { echo "smoke: both installs have the same TLS certificate" >&2; exit 1; }

# Migration: VM 3 is the home node with sync, a ZIM and a model.
cat > "$work/answers3" <<A
LANG=en
SERVICES=core,llm,mqtt,sync
INDEX=disk
SMOKE=1
A
mkdir -p "$work/fill/library" "$work/fill/models/chat"
cp "$(dirname "$0")/../crates/rustmad-core/tests/fixtures/wikibooks_be_all_nopic_2017-02.zim" "$work/fill/library/smoke.zim"
# A tiny GGUF header: sync copies files, nothing loads it.
printf 'GGUF\003\000\000\000' > "$work/fill/models/chat/smoke-tiny.gguf"
prepare 3 "$work/answers3" "$work/fill"
boot 3 8445
wait_done 3
check 3 8445
tok3=$(cat "$work/token3")
code=$(curl -sk --resolve rustmad.home:8445:127.0.0.1 -X POST -H "Authorization: Bearer $tok3" \
    https://rustmad.home:8445/c/sync/api/pair/code | sed -n 's/.*"code":"\([A-Z0-9-]*\)".*/\1/p')
[ -n "$code" ] || { echo "smoke: VM 3: no pair code" >&2; exit 1; }
# VM 4 pairs at first boot with 10.0.2.100 (guestfwd to VM 3's https) and takes everything.
cat > "$work/answers4" <<A
LANG=en
SERVICES=core,llm,mqtt
INDEX=disk
SMOKE=1
SYNC_PEER=10.0.2.100
SYNC_CODE=$code
A
prepare 4 "$work/answers4"
boot 4 8446 "10.0.2.100:443-cmd:nc 127.0.0.1 8445"
wait_done 4
check 4 8446
grep -q 'Migration stopped' "$work/serial4.log" && { echo "smoke: VM 4: the migration stopped" >&2; tail -n 40 "$work/serial4.log" >&2; exit 1; }
tok4=$(cat "$work/token4")
curl -sk --resolve rustmad.home:8446:127.0.0.1 -H "Authorization: Bearer $tok4" \
    https://rustmad.home:8446/ops/files | grep -q 'smoke.zim' ||
    { echo "smoke: VM 4: the ZIM of the home node is not in its files" >&2; exit 1; }
# The run report on the console: the models kind copied the model.
tr -d '\r' < "$work/serial4.log" | awk '/"kind": "models"/ { m = 1 } m && /"copied": 1/ { f = 1 } END { exit !f }' ||
    { echo "smoke: VM 4: the model of the home node was not copied" >&2; exit 1; }
echo "smoke: migration OK"
echo "SMOKE OK"
