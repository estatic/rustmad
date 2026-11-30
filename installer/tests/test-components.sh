#!/bin/sh
# Fake program bodies are in single quotes (expanded when they run); variables
# CORE_JAIL, MQTT_* and so on are read by lib/components.sh.
# shellcheck disable=SC2016,SC2034
# Components: core registry entries with tokens, the MQTT account
# `rustmad` (own topics only, only with confirmation), clearing the retained manifest.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/ui.sh"
. "$INSTALLER_LIB/components.sh"

LOG=$TMP/calls.log
: > "$LOG"
# jexec <jail> <command...> — the command runs right here (paths are in the temporary folder).
fake jexec 'echo "jexec $1" >> '"$LOG"'; shift; exec "$@"'
fake chown 'echo "chown $*" >> '"$LOG"
fake service 'echo "service $*" >> '"$LOG"
# mosquitto_passwd -U <file>: plain passwords → "hash".
fake mosquitto_passwd 'echo "mosquitto_passwd $*" >> '"$LOG"'
[ "$1" = -U ] || exit 3
sed "s/^\([^:]*\):.*/\1:\$7\$hashed/" "$2" > "$2.h" && mv "$2.h" "$2"'
# mosquitto_pub: arguments and the settings file (XDG_CONFIG_HOME/mosquitto_pub).
fake mosquitto_pub 'echo "mosquitto_pub $*" >> '"$LOG"'
cat "$XDG_CONFIG_HOME/mosquitto_pub" > '"$TMP"'/pub-config 2>/dev/null'

export COMPONENTS_TOML="$TMP/core/components.toml"
CORE_JAIL=aaael
MQTT_JAIL=aaaea
export MOSQUITTO_CONF="$TMP/mq/mosquitto.conf"
mkdir -p "$TMP/mq" "$TMP/comp"
cat > "$MOSQUITTO_CONF" <<EOF
listener 1883
password_file $TMP/mq/passwd
acl_file $TMP/mq/acl
EOF
printf 'netwatch:$7$old\n' > "$TMP/mq/passwd"
printf 'user netwatch\ntopic readwrite netwatch/#\n\n# bridge to Home Assistant\npattern read homeassistant/#\n' > "$TMP/mq/acl"
cp "$TMP/mq/acl" "$TMP/acl.before"
cp "$TMP/mq/passwd" "$TMP/passwd.before"

# --- mqtt_account: without confirmation — nothing.
MQTT_PASSWORD=secret-mqtt-pw
UI_YES=1
MQTT_CONFIRMED=0
mqtt_account "$MQTT_JAIL" > "$TMP/out" 2>&1
check "mqtt_account_needs_confirmation_acl" "$(cmp -s "$TMP/mq/acl" "$TMP/acl.before" && echo same)" "same"
check "mqtt_account_needs_confirmation_passwd" "$(cmp -s "$TMP/mq/passwd" "$TMP/passwd.before" && echo same)" "same"
check "mqtt_account_needs_confirmation_no_reload" "$(grep -c '^service' "$LOG")" "0"

# --- with the flag --mqtt-jail: user, ACL, reload; a repeat — no duplicates.
MQTT_CONFIRMED=1
mqtt_account "$MQTT_JAIL" > "$TMP/out" 2>&1
mqtt_account "$MQTT_JAIL" >> "$TMP/out" 2>&1
check "mqtt_account_adds_user_acl_once" "$(grep -c '^user rustmad$' "$TMP/mq/acl") $(grep -c '^topic readwrite rustmad/#$' "$TMP/mq/acl")" "1 1"
check "mqtt_acl_old_lines_kept" "$(head -n "$(wc -l < "$TMP/acl.before")" "$TMP/mq/acl" | cmp -s - "$TMP/acl.before" && echo same)" "same"
check "mqtt_passwd_user_once" "$(grep -c '^rustmad:' "$TMP/mq/passwd")" "1"
check "mqtt_passwd_hashed" "$(grep '^rustmad:' "$TMP/mq/passwd")" 'rustmad:$7$hashed'
check "mqtt_passwd_netwatch_kept" "$(grep -c '^netwatch:\$7\$old$' "$TMP/mq/passwd")" "1"
check "mqtt_reload" "$(grep -c '^service mosquitto reload' "$LOG")" "2"
check "mqtt_password_not_in_argv" "$(grep -c 'secret-mqtt-pw' "$LOG")" "0"
check "mqtt_password_not_printed" "$(grep -c 'secret-mqtt-pw' "$TMP/out")" "0"
check "mqtt_in_broker_jail" "$(grep -c "^jexec $MQTT_JAIL" "$LOG")" "$(grep -c '^jexec' "$LOG")"

# --- no password_file in the broker config — refusal, nothing changes.
printf 'listener 1883\n' > "$TMP/mq/bare.conf"
MOSQUITTO_CONF=$TMP/mq/bare.conf
check "mqtt_no_password_file_refused" "$( (mqtt_account "$MQTT_JAIL") > /dev/null 2>&1; echo $?)" "1"
MOSQUITTO_CONF=$TMP/mq/mosquitto.conf

# --- component_register: a line in components.toml (640 root:rustmad), the token is not printed.
: > "$LOG"
COMPONENT_JAIL=aaaeq
COMPONENT_TOKEN_FILE=$TMP/comp/token
component_register maps http://10.10.0.170:8096 > "$TMP/out" 2>&1
check "register_ok" "$?" "0"
tok=$(sed -n '/id = "maps"/,/^token/s/^token = "\(.*\)"$/\1/p' "$COMPONENTS_TOML")
check "register_token_64_hex" "$(printf '%s' "$tok" | grep -Ec '^[0-9a-f]{64}$')" "1"
check "register_base_url" "$(grep -c '^base_url = "http://10.10.0.170:8096"$' "$COMPONENTS_TOML")" "1"
check "register_toml_640" "$(stat -c %a "$COMPONENTS_TOML" 2>/dev/null || stat -f %Lp "$COMPONENTS_TOML")" "640"
check "register_toml_owner" "$(grep -c "^chown root:rustmad .*components.toml" "$LOG")" "1"
check "register_token_to_component" "$(cat "$COMPONENT_TOKEN_FILE")" "$tok"
check "register_token_file_600" "$(stat -c %a "$COMPONENT_TOKEN_FILE" 2>/dev/null || stat -f %Lp "$COMPONENT_TOKEN_FILE")" "600"
check "register_token_not_printed" "$(grep -c "$tok" "$TMP/out")" "0"
check "register_token_not_in_argv" "$(grep -c "$tok" "$LOG")" "0"

# A second component and a repeated registration of maps: one maps entry, hello intact, a new token.
component_register hello http://127.0.0.1:9000 > /dev/null 2>&1
component_register maps http://10.10.0.171:8096 > /dev/null 2>&1
check "register_replaces_entry" "$(grep -c '^id = "maps"$' "$COMPONENTS_TOML") $(grep -c '^id = "hello"$' "$COMPONENTS_TOML")" "1 1"
check "register_new_url" "$(grep -c '10.10.0.171' "$COMPONENTS_TOML")" "1"
check "register_bad_id_exit_2" "$( (component_register 'Maps' http://h:1) > /dev/null 2>&1; echo $?)" "2"
check "register_bad_url_exit_2" "$( (component_register maps 'ftp://h') > /dev/null 2>&1; echo $?)" "2"
check "register_quote_in_url_exit_2" "$( (component_register maps 'http://h:1"x') > /dev/null 2>&1; echo $?)" "2"

# Security review: a predictable "<file>.new" — a link to a foreign file does not overwrite it;
# the temporary file is created with umask 077 (the token is not visible before chmod).
echo victim > "$TMP/victim"
rm -f "$COMPONENT_TOKEN_FILE.new"
ln -s "$TMP/victim" "$COMPONENT_TOKEN_FILE.new"
component_register maps http://10.10.0.171:8096 > /dev/null 2>&1
check "put_ignores_symlink_new" "$(cat "$TMP/victim")" "victim"
check "put_token_written" "$(grep -Ec '^[0-9a-f]{64}$' "$COMPONENT_TOKEN_FILE")" "1"
check "put_uses_umask_077" "$(grep -c 'umask 077' "$INSTALLER_LIB/components.sh" | awk '{print ($1 >= 3) ? "yes" : "no"}')" "yes"

# --- component_unregister: remove the line, publish an empty retained manifest.
: > "$LOG"
component_unregister maps > "$TMP/out" 2>&1
check "unregister_removes_entry" "$(grep -c '^id = "maps"$' "$COMPONENTS_TOML") $(grep -c '^id = "hello"$' "$COMPONENTS_TOML")" "0 1"
check "unregister_clears_retain" "$(grep -c '^mosquitto_pub .*-r -n -t rustmad/components/maps/manifest' "$LOG")" "1"
check "unregister_pub_in_broker_jail" "$(grep -B1 '^mosquitto_pub' "$LOG" | grep -c "^jexec $MQTT_JAIL")" "1"
check "unregister_password_via_config" "$(grep -c '^-P secret-mqtt-pw$' "$TMP/pub-config") $(grep -c 'secret-mqtt-pw' "$LOG")" "1 0"
check "unregister_bad_id_exit_2" "$( (component_unregister '../x') > /dev/null 2>&1; echo $?)" "2"
finish
