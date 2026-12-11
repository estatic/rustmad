#!/bin/sh
# MQTT broker (Mosquitto) for the rustmad components: no anonymous access; the installer
# adds the `rustmad` account (mqtt_account) after this template.
. "$REPO/deploy/provision-lib.sh"
pkg_add mosquitto
put /usr/local/etc/mosquitto/mosquitto.conf 644 < "$REPO/deploy/mqtt/freebsd/mosquitto.conf"
# shellcheck disable=SC2016 # sh inside the jail expands the variables
in_jail sh -c 'for f in "$@"; do [ -f "$f" ] || install -m 600 -o mosquitto /dev/null "$f"; done' _ \
    /usr/local/etc/mosquitto/passwd /usr/local/etc/mosquitto/acl
in_jail install -d -o mosquitto -m 750 /var/db/mosquitto
svc_up mosquitto
