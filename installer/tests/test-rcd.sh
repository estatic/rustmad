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
# Every owner (install -o <user>) of a template is made by that template: a package may
# create no user (mosquitto 2.1 runs as nobody).
for f in "$REPO"/deploy/*/freebsd/provision.sh; do
    t=$(basename "$(dirname "$(dirname "$f")")")
    for u in $(grep -oE -- '-o [a-z_]+' "$f" | awk '{ print $2 }' | sort -u); do
        [ "$u" = root ] && continue
        check "provision_user_made_${t}_$u" "$(grep -cE "user_add(_uid)? .*\b$u\b" "$f" | awk '{ print ($1 > 0) }')" 1
    done
done
# daemon(8) without -f keeps the stdout of its starter: the first-boot installer pipe never
# closes and the install never ends.
for f in "$REPO"/deploy/*/freebsd/rc.d/*; do
    grep -q 'command="/usr/sbin/daemon"' "$f" || continue
    check "rcd_daemon_f_$(basename "$f")" "$(grep -c '^command_args="-f ' "$f")" 1
done
# The package rc script reads the broker pid from /var/run/mosquitto.pid; mosquitto writes it
# only with pid_file (without it: "not running", reload fails).
check "mqtt_conf_pid_file" "$(grep -cx 'pid_file /var/run/mosquitto.pid' "$REPO/deploy/mqtt/freebsd/mosquitto.conf")" 1
finish
