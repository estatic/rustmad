#!/bin/sh
# images/freebsd/dist.sh --list: the offline package list of the FreeBSD image.
set -u
D=$(cd "$(dirname "$0")/../freebsd" && pwd)/dist.sh
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
l=$(sh "$D" --list 2>/dev/null)
w() { printf '%s\n' "$l" | grep -cx "$1"; }
for p in kiwix-tools nginx mosquitto llama-cpp dnsmasq curl cage firefox seatd; do
    check "has_$p" "$(w "$p")" "1"
done
# Build tools and services outside the image: not in the package repository.
for p in rust git ollama qdrant; do
    check "no_$p" "$(w "$p")" "0"
done
check "one_per_line_sorted_unique" "$(printf '%s\n' "$l" | sort -u | tr '\n' ' ')" "$(printf '%s\n' "$l" | tr '\n' ' ')"
check "no_args_usage_exit_2" "$(sh "$D" >/dev/null 2>&1; echo $?)" "2"
exit "$fail"
