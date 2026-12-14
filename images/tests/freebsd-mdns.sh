#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# rc.d/rustmad_mdns: announces _rustmad._tcp on port 443 under the host name.
set -u
R=$(cd "$(dirname "$0")/../freebsd/overlay/usr/local/etc/rc.d" && pwd)/rustmad_mdns
P=$(cd "$(dirname "$0")/../freebsd" && pwd)/packages.txt
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
mkdir -p "$T/bin" "$T/etc"
fake() { n=$1; shift; printf '#!/bin/sh\n%s\n' "$*" > "$T/bin/$n"; chmod +x "$T/bin/$n"; }
fake dns-sd 'echo "dns-sd $*" >> '"$T"'/calls'
fake hostname 'echo laptop'
fake daemon 'echo "daemon $*" >> '"$T"'/calls; while [ $# -gt 0 ]; do case $1 in -*) [ "$1" = -p ] || [ "$1" = -P ] || [ "$1" = -T ] && shift; shift ;; *) break ;; esac; done; "$@"'
# A minimal rc.subr: run_rc_command start calls start_cmd.
cat > "$T/etc/rc.subr" <<'RC'
load_rc_config() { :; }
run_rc_command() { eval "\$start_cmd"; }
RC
check "rc_exists" "$([ -f "$R" ] && echo yes)" "yes"
sed "s|/etc/rc.subr|$T/etc/rc.subr|" "$R" > "$T/rc"
PATH="$T/bin:$PATH" sh "$T/rc" start > "$T/out" 2>&1
check "announce" "$(grep -c '^dns-sd -R laptop _rustmad._tcp local 443' "$T/calls" 2>/dev/null)" "1"
check "package" "$(grep -cx 'mDNSResponder' "$P")" "1"
C=$(cd "$(dirname "$0")/../freebsd/overlay/etc" && pwd)/rc.conf.local
check "mdnsd_enabled" "$(grep -cx 'mdnsd_enable="YES"' "$C")" "1"
check "announce_enabled" "$(grep -cx 'rustmad_mdns_enable="YES"' "$C")" "1"
exit $fail
