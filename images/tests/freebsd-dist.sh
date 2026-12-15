#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# images/freebsd/dist.sh --list: the offline package list of the FreeBSD image.
set -u
D=$(cd "$(dirname "$0")/../freebsd" && pwd)/dist.sh
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
l=$(sh "$D" --list 2>/dev/null)
w() { printf '%s\n' "$l" | grep -cx "$1"; }
for p in kiwix-tools nginx mosquitto llama-cpp curl; do
    check "has_$p" "$(w "$p")" "1"
done
# The host packages only build the image: a repository of their own, not shipped in it.
h=$(sh "$D" --host-list 2>/dev/null)
for p in dnsmasq cage firefox seatd; do
    check "host_has_$p" "$(printf '%s\n' "$h" | grep -cx "$p")" "1"
    check "jails_no_$p" "$(w "$p")" "0"
done
# Build tools and services outside the image: not in the package repository.
for p in rust git ollama qdrant; do
    check "no_$p" "$(w "$p")" "0"
done
check "one_per_line_sorted_unique" "$(printf '%s\n' "$l" | sort -u | tr '\n' ' ')" "$(printf '%s\n' "$l" | tr '\n' ' ')"
check "no_args_usage_exit_2" "$(sh "$D" >/dev/null 2>&1; echo $?)" "2"

# A full run with prebuilt binaries (RUSTMAD_DIST_BIN) and fake FreeBSD tools.
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/pre"
fake() { n=$1; shift; printf '#!/bin/sh\n%s\n' "$*" > "$T/bin/$n"; chmod +x "$T/bin/$n"; }
L=$T/log
fake uname 'echo FreeBSD'
fake cargo 'echo "cargo $*" >> '"$L"
fake pkg 'echo "pkg $*" >> '"$L"
fake fetch 'echo "fetch $*" >> '"$L"'; o=""; p=""; for a in "$@"; do [ "$p" = -o ] && o=$a; p=$a; done; echo x > "$o"'
fake git 'echo "git $*" >> '"$L"'; o=""; p=""; for a in "$@"; do [ "$p" = -o ] && o=$a; p=$a; done; [ -z "$o" ] || echo x > "$o"'
# ldd: a missing library for the names listed in $T/missing.
fake ldd 'echo "$1:"; if grep -qx "$(basename "$1")" '"$T"'/missing 2>/dev/null; then echo "  libfoo.so.1 => not found"; else echo "  libc.so.7 => /lib/libc.so.7"; fi'
B="rustmad-core rustmad-fetch rustmad-maps rustmad-mesh rustmad-sync versatiles sausagewiki zeroclaw"
for b in $B; do printf '#!/bin/sh\necho "%s 1.0"\n' "$b" > "$T/pre/$b"; chmod +x "$T/pre/$b"; done
cat > "$T/pre/rustmad-maps" <<'EOF'
#!/bin/sh
d=$(sed -n 's/^dir = "\(.*\)"$/\1/p' "$2"); mkdir -p "$d/assets"
EOF
drun() { rm -rf "${T:?}/out"; : > "$L"; PATH="$T/bin:$PATH" RUSTMAD_DIST_BIN="$T/pre" sh "$D" "$T/out" >> "$L" 2>&1; }

drun
check "prebuilt_exit" "$?" "0"
n=0; for b in $B; do [ -x "$T/out/bin/$b" ] && n=$((n + 1)); done
check "prebuilt_copied" "$n" "8"
check "maps_assets" "$([ -s "$T/out/bin/maps-assets.tar" ] && echo yes)" "yes"
check "no_cargo_with_prebuilt" "$(grep -c '^cargo ' "$L")" "0"
check "host_repo_fetched" "$(grep -c "^pkg fetch .*-o $T/out/hostpkg .*firefox" "$L") $(grep -c "^pkg repo $T/out/hostpkg\$" "$L")" "1 1"
check "jail_repo_no_firefox" "$(grep "^pkg fetch .*-o $T/out/pkg " "$L" | grep -c firefox)" "0"

mv "$T/pre/zeroclaw" "$T/zc"
if drun; then r=no; else r=yes; fi
check "missing_binary_fails" "$r $(grep -c 'no zeroclaw' "$L")" "yes 1"
mv "$T/zc" "$T/pre/zeroclaw"

echo rustmad-sync > "$T/missing"
if drun; then r=no; else r=yes; fi
check "ldd_not_found_fails" "$r $(grep -c 'rustmad-sync: a library is missing' "$L") $(grep -c '^pkg fetch' "$L")" "yes 1 0"
exit "$fail"
