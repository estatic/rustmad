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

# The proxy certificate (public) from the core jail, and the Firefox policy that trusts it.
mkdir -p "$(dirname "$cert")" "$(dirname "$policy")"
if jexec rustmad-core cat /usr/local/etc/nginx/tls/home.crt > "$cert.new" 2>/dev/null &&
    head -n 1 "$cert.new" | grep -q '^-----BEGIN CERTIFICATE-----$'; then
    mv -f "$cert.new" "$cert"
else
    rm -f "$cert.new"
fi
cat > "$policy" <<JSON
{
  "policies": {
    "Certificates": { "Install": ["$cert"] },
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
