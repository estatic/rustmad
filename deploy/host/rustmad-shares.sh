#!/bin/sh
# rustmad shares between jails (nullfs): the core library into the Kiwix jail (ro), a
# component's data folder into the download queue jail (rw).
# Runs on the host at boot (rc.d/rustmad_shares, before the jails) and from the installer.
# Journal: lines "<env a> <env b> <source> <destination> nullfs <ro|rw>,late 0 0".
#
# Security: the paths are inside jails. Before each mount — realpath of the source
# and the destination; a path with a link (swapped from the jail) — refusal and a syslog entry.
# At boot the script runs before the jails start: jail processes have no time to swap a path.
# A failure never stops the host boot (unlike a line in /etc/fstab).
journal=${1:-/var/db/rustmad-installer/shares}
[ -f "$journal" ] || exit 0
while read -r _a _b src dst _fs opts _rest; do
    [ -n "$dst" ] || continue
    if mount -p | awk -v d="$dst" '$2 == d { f = 1 } END { exit !f }'; then
        continue
    fi
    if [ -z "${RUSTMAD_SHARES_NOCHECK_DIR:-}" ] && { [ ! -d "$src" ] || [ ! -d "$dst" ]; }; then
        logger -t rustmad_shares "skip: no folder $src or $dst"
        continue
    fi
    if [ "$(realpath "$src" 2>/dev/null)" != "$src" ] || [ "$(realpath "$dst" 2>/dev/null)" != "$dst" ]; then
        logger -t rustmad_shares "refused: a link in the path ($src -> $dst)"
        continue
    fi
    case $opts in rw*) mode=rw ;; *) mode=ro ;; esac
    mount -t nullfs -o "$mode" "$src" "$dst" || logger -t rustmad_shares "mount failed: $src -> $dst"
done < "$journal"
exit 0
