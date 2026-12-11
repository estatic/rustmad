#!/bin/sh
# rustmad-kiosk.sh — on a machine with a display: Firefox in cage shows rustmad. A machine
# without a GPU device (/dev/dri/card*, e.g. a VM) gets nothing: use a browser elsewhere.
# The core accepts only rustmad.home (the proxy certificate name, allowed_hosts): the host
# maps it to the core jail. Firefox trusts this machine's proxy certificate by a policy.
# Not ready yet (first boot, slow start) → a local welcome page that opens rustmad later.
# Env (tests): RUSTMAD_DRI_DIR, RUSTMAD_KIOSK_CERT, RUSTMAD_FIREFOX_POLICY, RUSTMAD_KIOSK_HOSTS,
# RUSTMAD_KIOSK_DIRECT=1 (run cage in the foreground as the current user).
set -u
dri=${RUSTMAD_DRI_DIR:-/dev/dri}
cert=${RUSTMAD_KIOSK_CERT:-/usr/local/etc/rustmad/kiosk/home.crt}
policy=${RUSTMAD_FIREFOX_POLICY:-/usr/local/lib/firefox/distribution/policies.json}
hosts=${RUSTMAD_KIOSK_HOSTS:-/etc/hosts}
url=https://rustmad.home/
welcome=file:///usr/local/share/rustmad/kiosk/welcome.html

set -- "$dri"/card*
[ -e "$1" ] || exit 0

grep -q '^10\.77\.0\.10[[:space:]]*rustmad\.home$' "$hosts" 2>/dev/null ||
    echo "10.77.0.10 rustmad.home" >> "$hosts"

# The proxy certificate (public) from the core jail, pinned once: a later boot never reads it
# again (a compromised jail cannot swap in a CA). Trusted only when it is a server leaf
# (CA:FALSE) whose names are all under .home.
mkdir -p "$(dirname "$cert")" "$(dirname "$policy")"
# cert_ok <file> — a server leaf for .home names only: openssl's purpose check says no CA and
# a server, the text has only plain characters, exactly one CA:FALSE and no CA:TRUE, and every
# subject alternative name is a DNS name under .home (anything else refuses, never skipped).
cert_ok() {
    head -n 1 "$1" | grep -q '^-----BEGIN CERTIFICATE-----$' || return 1
    _p=$(openssl x509 -in "$1" -noout -purpose 2>/dev/null) || return 1
    printf '%s\n' "$_p" | grep -qx 'SSL server CA : No' || return 1
    printf '%s\n' "$_p" | grep -qx 'SSL server : Yes' || return 1
    _ext=$(openssl x509 -in "$1" -noout -ext basicConstraints,subjectAltName 2>/dev/null) || return 1
    printf '%s\n' "$_ext" | LC_ALL=C grep -q '[^A-Za-z0-9.:, -]' && return 1
    [ "$(printf '%s\n' "$_ext" | grep -c 'CA:')" = 1 ] || return 1
    printf '%s\n' "$_ext" | grep -qx '[[:space:]]*CA:FALSE' || return 1
    _san=$(printf '%s\n' "$_ext" | awk 'f { print; exit } /Subject Alternative Name:/ { f = 1 }')
    [ -n "$_san" ] || return 1
    printf '%s\n' "$_san" | tr -d ' ' | tr ',' '\n' | grep -qvx 'DNS:[a-z0-9-]*\.home' && return 1
    return 0
}
if [ ! -s "$cert" ]; then
    if jexec rustmad-core cat /usr/local/etc/nginx/tls/home.crt > "$cert.new" 2>/dev/null &&
        cert_ok "$cert.new"; then
        mv -f "$cert.new" "$cert"
    else
        rm -f "$cert.new"
        echo "rustmad-kiosk: the proxy certificate is not a server certificate for .home names; not trusted" >&2
    fi
fi
_install=""
[ -s "$cert" ] && _install="\"$cert\""
cat > "$policy" <<JSON
{
  "policies": {
    "Certificates": { "Install": [$_install] },
    "DisableAppUpdate": true,
    "DisableTelemetry": true,
    "DontCheckDefaultBrowser": true,
    "OverrideFirstRunPage": "",
    "Homepage": { "URL": "$url", "Locked": true }
  }
}
JSON

if curl -sk -o /dev/null --max-time 5 "$url"; then start=$url; else start=$welcome; fi

if [ "${RUSTMAD_KIOSK_DIRECT:-0}" = 1 ]; then
    service seatd onestart
    cage -- firefox --kiosk "$start"
    exit 0
fi
id kiosk >/dev/null 2>&1 || pw useradd kiosk -m -G video -s /usr/sbin/nologin -c "rustmad kiosk"
service seatd onestart
uid=$(id -u kiosk)
run=/var/run/user/$uid
install -d -o kiosk -m 700 "$run"
/usr/sbin/daemon -f -u kiosk -r /usr/bin/env HOME=/home/kiosk XDG_RUNTIME_DIR="$run" \
    cage -- firefox --kiosk "$start"
