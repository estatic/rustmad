#!/bin/sh
# images/smoke-freebsd.sh <img.xz> — boot the FreeBSD image twice in QEMU (no outside network)
# with an answers file, wait for the first-boot install, check rustmad over https.
# Needs: qemu-system-x86_64 (KVM), OVMF, mtools, curl, openssl, sfdisk, xz. Prints SMOKE OK.
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <img.xz>" >&2; exit 2; }
img=$1
OVMF=${OVMF:-/usr/share/ovmf/OVMF.fd}
WAIT=${SMOKE_WAIT_SECS:-2400}
work=$(mktemp -d)
pids=""
cleanup() { for p in $pids; do kill "$p" 2>/dev/null || true; done; rm -rf "$work"; }
trap cleanup EXIT

cat > "$work/answers" <<A
LANG=en
SERVICES=core,kiwix,sausagewiki,fetch,maps,mesh,mqtt,llm,assistant
INDEX=disk
MESH_NODE_URL=http://10.77.0.250
SMOKE=1
A

# prepare <n> — disk copy n with the answers file in its EFI partition.
prepare() {
    d=$work/disk$1.raw
    xz -dc "$img" > "$d"
    truncate -s 16G "$d"
    start=$(sfdisk -d "$d" | awk -F'[=,]' '/C12A7328-F81F-11D2-BA4B-00A0C93EC93B/ { gsub(/ /, "", $2); print $2; exit }')
    [ -n "$start" ] || { echo "smoke: no EFI partition in the image" >&2; exit 1; }
    mcopy -o -i "$d@@$((start * 512))" "$work/answers" ::/rustmad-answers
}

# boot <n> <https port>
boot() {
    qemu-system-x86_64 -enable-kvm -m 6G -smp 2 -bios "$OVMF" \
        -drive "file=$work/disk$1.raw,format=raw,if=virtio" \
        -nic "user,model=virtio-net-pci,restrict=on,hostfwd=tcp:127.0.0.1:$2-:443" \
        -display none -serial "file:$work/serial$1.log" &
    pids="$pids $!"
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

prepare 1
prepare 2
boot 1 8443
boot 2 8444
wait_done 1
wait_done 2
check 1 8443
check 2 8444
# Each install makes its own secrets.
[ "$(cat "$work/token1")" != "$(cat "$work/token2")" ] || { echo "smoke: both installs have the same token" >&2; exit 1; }
[ "$(cat "$work/fp1")" != "$(cat "$work/fp2")" ] || { echo "smoke: both installs have the same TLS certificate" >&2; exit 1; }
echo "SMOKE OK"
