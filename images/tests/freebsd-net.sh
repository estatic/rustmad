#!/bin/sh
# The FreeBSD image network: internal jail bridge, dnsmasq (DHCP, fixed addresses), pf.
# pfctl -nf and dnsmasq --test run only where the tools exist (FreeBSD CI).
set -u
O=$(cd "$(dirname "$0")/../freebsd/overlay" 2>/dev/null && pwd) || O=/nonexistent
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
has() { grep -cxF "$2" "$O/$1" 2>/dev/null || echo 0; }

R=etc/rc.conf.d/rustmad-net
check "rc_bridge" "$(has $R 'cloned_interfaces="bridge1"')" "1"
check "rc_bridge_addr" "$(has $R 'ifconfig_bridge1="inet 10.77.0.1/24 up"')" "1"
check "rc_uplink_dhcp" "$(has $R 'ifconfig_DEFAULT="SYNCDHCP group uplink"')" "1"
for v in gateway_enable pf_enable dnsmasq_enable jail_enable; do
    check "rc_$v" "$(has $R "$v=\"YES\"")" "1"
done

E=usr/local/etc/rustmad/image.env
D=/usr/local/share/rustmad/dist
check "env_image" "$(has $E 'RUSTMAD_IMAGE=1')" "1"
check "env_bridge" "$(has $E 'RUSTMAD_JAIL_BRIDGE=bridge1')" "1"
check "env_backend" "$(has $E 'RUSTMAD_BACKEND=jail')" "1"
check "env_base" "$(has $E "RUSTMAD_BASE_TXZ=$D/base.txz")" "1"
check "env_pkg" "$(has $E "RUSTMAD_PKG_REPO=$D/pkg")" "1"
check "env_bin" "$(has $E "RUSTMAD_PREBUILT_DIR=$D/bin")" "1"
check "env_llm" "$(has $E 'RUSTMAD_LLM_ENGINE=llamacpp')" "1"
check "env_no_secrets" "$(grep -ci 'token\|password' "$O/$E" 2>/dev/null)" "0"

M=usr/local/etc/dnsmasq.conf
check "dns_iface" "$(has $M 'interface=bridge1')" "1"
check "dns_bind" "$(has $M 'bind-interfaces')" "1"
check "dns_range" "$(has $M 'dhcp-range=10.77.0.50,10.77.0.250,12h')" "1"
check "dns_core" "$(has $M 'dhcp-host=rustmad-core,10.77.0.10')" "1"
check "dns_assistant" "$(has $M 'dhcp-host=rustmad-assistant,10.77.0.11')" "1"
check "dns_domain" "$(has $M 'domain=jail')" "1"
check "dns_core_name" "$(has $M 'address=/rustmad.home/10.77.0.10')" "1"

P=etc/pf.conf
check "pf_nat_uplink" "$(has $P 'nat on uplink inet from 10.77.0.0/24 to ! 10.77.0.0/24 -> (uplink:0)')" "1"
check "pf_rdr_web" "$(has $P 'rdr pass on ! bridge1 inet proto tcp to port { 80 443 } -> 10.77.0.10')" "1"
check "pf_rdr_kiosk" "$(has $P 'rdr pass on lo0 inet proto tcp from any to 127.0.0.1 port 443 -> 10.77.0.10')" "1"
check "pf_assistant_only_core" "$(has $P 'block in quick inet proto tcp from ! 10.77.0.10 to 10.77.0.11 port 42617')" "1"

if command -v pfctl >/dev/null 2>&1 && [ "$(uname)" = FreeBSD ]; then
    check "pf_parses" "$(pfctl -nf "$O/$P" >/dev/null 2>&1 && echo yes)" "yes"
else
    echo "skip pf_parses: no pfctl"
fi
if command -v dnsmasq >/dev/null 2>&1; then
    check "dnsmasq_parses" "$(dnsmasq --test -C "$O/$M" >/dev/null 2>&1 && echo yes)" "yes"
else
    echo "skip dnsmasq_parses: no dnsmasq"
fi
exit "$fail"
