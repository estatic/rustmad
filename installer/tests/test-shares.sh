#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# deploy/host/rustmad-shares.sh: mounting the shared library at host boot.
# Before each mount — realpath of the source and the destination: a link from the jail — refusal.
. "$(dirname "$0")/lib.sh"
REPO=$(cd "$INSTALLER/.." && pwd)
J=$TMP/shares
cat > "$J" <<J
rustmad-core rustmad-kiwix /j/core/var/db/rustmad/library /j/kiwix/var/db/kiwix/shared nullfs ro,late 0 0
rustmad-core rustmad-k2 /j/core/var/db/rustmad/library /j/k2/var/db/kiwix/shared nullfs ro,late 0 0
rustmad-core rustmad-k3 /j/evil/var/db/rustmad/library /j/k3/var/db/kiwix/shared nullfs ro,late 0 0
rustmad-core rustmad-k4 /j/core/var/db/rustmad/library /j/k4/var/db/kiwix/shared nullfs ro,late 0 0
rustmad-maps rustmad-fetch /j/maps/var/db/rustmad-maps /j/fetch/var/db/rustmad-fetch/data/maps nullfs rw,late 0 0
rustmad-maps rustmad-f2 /j/maps/var/db/rustmad-maps /j/f2/var/db/rustmad-fetch/data/maps nullfs rw,late 0 0
J
# k2: the destination is a link; k3: the source is a link; k4: already mounted.
fake realpath 'case "$1" in /j/k2/* | /j/f2/*) echo /etc ;; /j/evil/*) echo /root ;; *) echo "$1" ;; esac'
fake mount 'if [ "$1" = -p ]; then echo "/j/core/var/db/rustmad/library /j/k4/var/db/kiwix/shared nullfs ro 0 0"; else echo "mount $*" >> '"$TMP"'/mount.log; fi'
fake logger 'echo "logger $*" >> '"$TMP"'/logger.log'
RUSTMAD_SHARES_NOCHECK_DIR=1 sh "$REPO/deploy/host/rustmad-shares.sh" "$J"
check "mounts_good" "$(grep -c 'mount -t nullfs -o ro /j/core/var/db/rustmad/library /j/kiwix/var/db/kiwix/shared' "$TMP/mount.log")" "1"
check "mounts_rw_share" "$(grep -c 'mount -t nullfs -o rw /j/maps/var/db/rustmad-maps /j/fetch/var/db/rustmad-fetch/data/maps' "$TMP/mount.log")" "1"
check "old_lines_stay_ro" "$(grep -c -- '-o rw /j/core' "$TMP/mount.log")" "0"
check "refuses_symlinked_rw_dst" "$(grep -c 'f2' "$TMP/mount.log")" "0"
check "refuses_symlinked_dst" "$(grep -c 'k2' "$TMP/logger.log")" "1"
check "refuses_symlinked_src" "$(grep -c 'evil' "$TMP/logger.log")" "1"
check "skips_mounted" "$(grep -c 'k4' "$TMP/mount.log")" "0"
sh "$REPO/deploy/host/rustmad-shares.sh" "$TMP/nope"
check "missing_journal_ok" "$?" "0"
finish
