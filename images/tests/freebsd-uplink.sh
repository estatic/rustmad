#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# rustmad-uplink.sh: DHCP and the pf group "uplink" for the real network interfaces only.
set -u
S=$(cd "$(dirname "$0")/../freebsd/overlay/usr/local/libexec" 2>/dev/null && pwd)/rustmad-uplink.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
mkdir -p "$T/bin"
printf '#!/bin/sh\n[ "$1" = -l ] && { echo "em0 lo0 bridge1 epair50a re0 wlan0 pflog0 tap0 ue0"; exit 0; }\necho "ifconfig $*" >> %s/calls\n' "$T" > "$T/bin/ifconfig"
chmod +x "$T/bin/ifconfig"
printf 'ifconfig_re0="inet 192.0.2.5/24"\n' > "$T/rc.conf"
: > "$T/rc.conf.local"
PATH="$T/bin:$PATH" RC_CONF="$T/rc.conf" RC_LOCAL="$T/rc.conf.local" WPA_CONF="$T/wpa.conf" sh "$S"
L=$T/rc.conf.local
check "em0_dhcp" "$(grep -cx 'ifconfig_em0="SYNCDHCP group uplink"' "$L")" "1"
check "usb_dhcp" "$(grep -cx 'ifconfig_ue0="SYNCDHCP group uplink"' "$L")" "1"
check "user_setting_kept" "$(grep -c 're0' "$L")" "0"
check "no_virtual" "$(grep -c 'lo0\|bridge1\|epair\|pflog\|tap0' "$L")" "0"
# rc read rc.conf before this script: netif does not see the new line at this boot, so the
# group is set now (pf NAT of the jails needs it); DHCP comes from devd, which reads it again.
check "group_now" "$(grep -c '^ifconfig em0 group uplink$' "$T/calls") $(grep -c '^ifconfig ue0 group uplink$' "$T/calls")" "1 1"
check "group_only_new" "$(grep -vc ' em0 \| ue0 ' "$T/calls")" "0"
check "wlan_needs_wpa_conf" "$(grep -c wlan0 "$L")" "0"
: > "$T/wpa.conf"
PATH="$T/bin:$PATH" RC_CONF="$T/rc.conf" RC_LOCAL="$T/rc.conf.local" WPA_CONF="$T/wpa.conf" sh "$S"
check "wlan_with_wpa" "$(grep -cx 'ifconfig_wlan0="WPA SYNCDHCP group uplink"' "$L")" "1"
check "idempotent" "$(grep -c 'ifconfig_em0' "$L")" "1"
check "group_once" "$(grep -c '^ifconfig em0 group uplink$' "$T/calls")" "1"
exit "$fail"
