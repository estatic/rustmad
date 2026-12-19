#!/bin/sh
# rustmad-uplink.sh — DHCP and the pf group "uplink" for the real network interfaces.
# Adds ifconfig_<if> to rc.conf.local only where neither file sets it: a setting of the user
# stays. Virtual interfaces (loopback, bridges, jail epairs, tunnels, pf) are skipped. A Wi-Fi
# wlan gets WPA only when wpa_supplicant.conf exists. A new interface also joins the group at once.
# Env (tests): RC_CONF, RC_LOCAL, WPA_CONF.
set -u
rc=${RC_CONF:-/etc/rc.conf}
loc=${RC_LOCAL:-/etc/rc.conf.local}
wpa=${WPA_CONF:-/etc/wpa_supplicant.conf}
set_in() { [ -f "$2" ] && grep -q "^ifconfig_$1=" "$2"; }
for i in $(ifconfig -l); do
    case $i in
        lo* | bridge* | epair* | pflog* | pfsync* | tap* | tun* | gif* | gre* | enc* | vlan* | lagg* | wg* | ipsec*) continue ;;
    esac
    set_in "$i" "$rc" && continue
    set_in "$i" "$loc" && continue
    case $i in
        wlan*)
            [ -f "$wpa" ] || continue
            echo "ifconfig_$i=\"WPA SYNCDHCP group uplink\"" >> "$loc"
            ;;
        *) echo "ifconfig_$i=\"SYNCDHCP group uplink\"" >> "$loc" ;;
    esac
    # rc read rc.conf before this script, so netif does not apply the new line at this boot
    # (devd starts DHCP, it reads the file again). Set the group now: the pf NAT of the jails
    # (nat on uplink) needs it at the first boot too.
    ifconfig "$i" group uplink
done
exit 0
