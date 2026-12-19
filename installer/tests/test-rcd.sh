#!/bin/sh
# The rc.d scripts of the templates: a service that runs as its own user under daemon -P writes
# the pidfile in /var/run as that user, so the script creates the file first (start_precmd).
# Without it: "daemon: ppidfile ... Permission denied" and the service never starts.
. "$(dirname "$0")/lib.sh"
REPO=$(cd "$INSTALLER/.." && pwd)
for f in "$REPO"/deploy/*/freebsd/rc.d/*; do
    [ -f "$f" ] || continue
    grep -q -- '-P \${pidfile}' "$f" || continue
    grep -q '_user:=' "$f" || continue
    n=$(basename "$f")
    check "rcd_pidfile_owned_$n" "$(grep -c 'install -o "\${[a-z_]*_user}" -m 644 /dev/null "\${pidfile}"' "$f") $(grep -c '^start_precmd=' "$f")" "1 1"
done
finish
