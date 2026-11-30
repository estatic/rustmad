#!/bin/sh
# Test of the sausagewiki rc script precmd without FreeBSD: rc.subr and install are stubs.
# Run: sh deploy/sausagewiki/freebsd/test-precmd.sh
set -u
here=$(dirname "$0")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
log="$tmp/install.log"

# The script without the rc.subr lines: only the variables and functions are loaded.
sed -e '/^\. \/etc\/rc.subr/d' -e '/^run_rc_command/d' "$here/rc.d/sausagewiki" > "$tmp/rc"
load_rc_config() { :; }
install() { echo "install $*" >> "$log"; }

fail=0
check() { # name, database path, whether install -d is expected
    : > "$log"
    sausagewiki_db="$2"
    . "$tmp/rc"
    sausagewiki_precmd
    if grep -q "install -d" "$log"; then got=yes; else got=no; fi
    if [ "$got" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: install -d=$got, want $3"; fail=1; fi
}

mkdir -p "$tmp/existing"
check "existing parent dir is left alone" "$tmp/existing/wiki.db" no
check "missing parent dir is created" "$tmp/missing/wiki.db" yes
exit $fail
