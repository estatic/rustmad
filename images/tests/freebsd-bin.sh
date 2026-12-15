#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# images/freebsd/bin.sh with fake uname, cargo, git, curl, fetch, tar, sha256sum, sha256, rustc.
set -u
H=$(cd "$(dirname "$0")/../freebsd" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
mkdir -p "$T/bin" "$T/sysroot"
fake() { n=$1; shift; printf '#!/bin/sh\n%s\n' "$*" > "$T/bin/$n"; chmod +x "$T/bin/$n"; }
L=$T/log
ZC=6e83982340297d4682c5399792549ee9e2f275f0
SWSHA=9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57
fake uname 'cat '"$T"'/os'
# cargo: logs its arguments and the cross variables, then makes the binaries it was asked for.
fake cargo 'echo "cargo $* | pkgsys=${PKG_CONFIG_SYSROOT_DIR:-} linker=${CARGO_TARGET_X86_64_UNKNOWN_FREEBSD_LINKER:-} cflags=${CFLAGS_x86_64_unknown_freebsd:-}" >> '"$L"'
rel=release; case " $* " in *" --target x86_64-unknown-freebsd "*) rel=x86_64-unknown-freebsd/release ;; esac
d=$CARGO_TARGET_DIR/$rel; mkdir -p "$d"
mk() { printf "#!/bin/sh\n" > "$1"; chmod +x "$1"; }
case "$1" in
    install) root=""; prev=""; for a in "$@"; do [ "$prev" = --root ] && root=$a; prev=$a; done
             mkdir -p "$root/bin"; mk "$root/bin/versatiles" ;;
    build) prev=""; any=0
           for a in "$@"; do case "$prev" in -p|--bin) mk "$d/$a"; any=1 ;; esac; prev=$a; done
           [ "$any" = 1 ] || mk "$d/sausagewiki" ;;
esac'
fake git 'echo "git $*" >> '"$L"'; case " $* " in *" rev-parse "*) echo '"$ZC"' ;; *" init "*) eval "d=\${$#}"; mkdir -p "$d" ;; esac; exit 0'
fake curl 'echo "curl $*" >> '"$L"'; o=""; prev=""; for a in "$@"; do [ "$prev" = -o ] && o=$a; prev=$a; done; echo x > "$o"'
fake fetch 'echo "fetch $*" >> '"$L"'; o=""; prev=""; for a in "$@"; do [ "$prev" = -o ] && o=$a; prev=$a; done; echo x > "$o"'
fake tar 'echo "tar $*" >> '"$L"'; exit 0'
fake sha256sum 'echo "$(cat '"$T"'/sha)  $1"'
fake sha256 'cat '"$T"'/sha'
fake rustc 'case "$1" in --print) echo /rust ;; -vV) echo "host: x86_64-unknown-linux-gnu" ;; esac'
run() {
    rm -rf "${T:?}/out" "${T:?}/target"; : > "$L"
    PATH="$T/bin:$PATH" CARGO_TARGET_DIR="$T/target" RUSTMAD_FREEBSD_SYSROOT="$T/sysroot" \
        sh "$H/bin.sh" "$T/out" >> "$L" 2>&1
}

echo Linux > "$T/os"; echo "$SWSHA" > "$T/sha"
run
check "cross_exit" "$?" "0"
check "cross_target" "$(grep '^cargo ' "$L" | grep -vc -- '--target x86_64-unknown-freebsd ')" "0"
check "cross_pkg_config" "$(grep -c "^cargo .*pkgsys=$T/sysroot " "$L")" "$(grep -c '^cargo ' "$L")"
check "cross_linker" "$(grep -c '^cargo .*linker=clang ' "$L")" "$(grep -c '^cargo ' "$L")"
check "cross_cflags" "$(grep -c "^cargo .*cflags=--target=x86_64-unknown-freebsd15.2 --sysroot=$T/sysroot" "$L")" "$(grep -c '^cargo ' "$L")"
# Every build uses the lockfile of its source: no dependency changes between two builds.
check "all_locked" "$(grep '^cargo ' "$L" | grep -vc -- '--locked')" "0"
check "zeroclaw_pin" "$(grep -c "^git .*fetch .* $ZC\$" "$L")" "1"
check "versatiles_pin" "$(grep -c '^cargo install .*versatiles@5.16.0' "$L")" "1"
n=0
for b in rustmad-core rustmad-fetch rustmad-maps rustmad-mesh rustmad-sync versatiles sausagewiki zeroclaw; do
    [ -x "$T/out/$b" ] && n=$((n + 1))
done
check "all_eight" "$n" "8"

echo FreeBSD > "$T/os"
run
check "native_exit" "$?" "0"
check "native_no_target" "$(grep -c -- '--target' "$L")" "0"

echo Linux > "$T/os"; echo 0000 > "$T/sha"
if run; then r=no; else r=yes; fi
check "sha_mismatch_fails" "$r" "yes"
check "sha_mismatch_no_sausagewiki" "$([ -e "$T/out/sausagewiki" ] && echo yes || echo no)" "no"
exit "$fail"
