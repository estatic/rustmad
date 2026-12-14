#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# rustmad-kiosk.sh: Firefox in cage on machines with a display; nothing on a VM.
set -u
S=$(cd "$(dirname "$0")/../freebsd/overlay/usr/local/libexec" && pwd)/rustmad-kiosk.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
mkdir -p "$T/bin" "$T/dri"
fake() { n=$1; shift; printf '#!/bin/sh\n%s\n' "$*" > "$T/bin/$n"; chmod +x "$T/bin/$n"; }
fake cage 'echo "cage $*" >> '"$T"'/calls'
fake curl 'echo "curl $*" >> '"$T"'/calls; [ -f '"$T"'/up ]'
fake jexec 'echo "jexec $*" >> '"$T"'/calls; printf -- "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n"'
# openssl x509 -noout -ext ...: the fields of the jail certificate ($T/ca-true: a CA).
fake openssl 'case "$*" in *-purpose*) if [ -f '"$T"'/ca-true ] || [ -f '"$T"'/purpose-ca ]; then echo "SSL server CA : Yes"; else echo "SSL server : Yes"; echo "SSL server CA : No"; fi; exit 0 ;; esac
if [ -f '"$T"'/ca-true ]; then printf "X509v3 Basic Constraints: critical\n    CA:TRUE\nX509v3 Subject Alternative Name:\n    DNS:rustmad.home\n";
elif [ -f '"$T"'/ip-san ]; then printf "X509v3 Basic Constraints: critical\n    CA:FALSE\nX509v3 Subject Alternative Name:\n    DNS:rustmad.home, IP Address:1.2.3.4\n";
else printf "X509v3 Basic Constraints: critical\n    CA:FALSE\nX509v3 Subject Alternative Name:\n    DNS:rustmad.home, DNS:kiwix.home, DNS:wiki.home\n"; fi'
fake service 'echo "service $*" >> '"$T"'/calls'
fake pw 'echo "pw $*" >> '"$T"'/calls'
run() {
    rm -f "$T/calls"
    PATH="$T/bin:$PATH" RUSTMAD_DRI_DIR="$T/dri" RUSTMAD_KIOSK_DIRECT=1 \
        RUSTMAD_KIOSK_CERT="$T/kiosk/home.crt" RUSTMAD_FIREFOX_POLICY="$T/ff/policies.json" \
        RUSTMAD_KIOSK_HOSTS="$T/hosts" sh "$S" > "$T/out" 2>&1
}
: > "$T/hosts"

run
check "no_card_exit_0" "$?" "0"
check "no_card_no_cage" "$(cat "$T/calls" 2>/dev/null | grep -c '^cage')" "0"

: > "$T/dri/card0"; : > "$T/up"
run
check "card_exit_0" "$?" "0"
check "card_seatd" "$(grep -c '^service seatd onestart' "$T/calls")" "1"
# The core accepts only the host name rustmad.home (its certificate name and allowed_hosts).
check "card_kiosk_url" "$(grep '^cage' "$T/calls")" "cage -- firefox --kiosk https://rustmad.home/"
check "hosts_line" "$(grep -cx '10.77.0.10 rustmad.home' "$T/hosts")" "1"
check "policy_cert" "$(grep -c "\"Install\": \\[\"$T/kiosk/home.crt\"\\]" "$T/ff/policies.json")" "1"
check "cert_copied" "$(head -n 1 "$T/kiosk/home.crt")" "-----BEGIN CERTIFICATE-----"
run
check "hosts_once" "$(grep -c 'rustmad.home' "$T/hosts")" "1"

# Not answering yet: the welcome page (it opens the app when it answers).
rm -f "$T/up"
run
check "not_up_welcome" "$(grep '^cage' "$T/calls")" "cage -- firefox --kiosk file:///usr/local/share/rustmad/kiosk/welcome.html"
# The certificate is pinned once: a later boot does not read it from the jail again.
run
check "pinned_no_reread" "$(grep -c '^jexec' "$T/calls")" "0"
# A CA certificate (or one with names outside .home) is never trusted.
rm -rf "$T/kiosk" "$T/ff"; : > "$T/ca-true"
run
check "ca_refused_not_pinned" "$([ -f "$T/kiosk/home.crt" ] && echo yes || echo no)" "no"
check "ca_refused_policy_empty" "$(grep -c '"Install": \[\]' "$T/ff/policies.json")" "1"
check "ca_refused_said" "$(grep -c 'not a server certificate' "$T/out")" "1"
# A name that is not a .home DNS name (here an IP address): refused, not skipped.
rm -rf "$T/kiosk" "$T/ff" "$T/ca-true"; : > "$T/ip-san"
run
check "ip_san_refused" "$([ -f "$T/kiosk/home.crt" ] && echo yes || echo no)" "no"
rm -f "$T/ip-san"
# The text says CA:FALSE but openssl's own purpose check calls it a CA: refused.
rm -rf "$T/kiosk" "$T/ff"; : > "$T/purpose-ca"
run
check "purpose_ca_refused" "$([ -f "$T/kiosk/home.crt" ] && echo yes || echo no)" "no"
rm -f "$T/purpose-ca"
exit "$fail"
