# rustmad components (contract v1, docs/component-contract.md): the core registry, the MQTT account.
#
# Environment (shell variables; secrets are not exported):
#   CORE_JAIL          — the core jail (name in the FreeBSD kernel, for jexec);
#   MQTT_JAIL          — the Mosquitto broker jail (for component_unregister);
#   MQTT_PASSWORD      — password of the `rustmad` account;
#   MQTT_CONFIRMED=1   — the broker may be changed without a question (flag --mqtt-jail);
#   COMPONENT_JAIL, COMPONENT_TOKEN_FILE [, COMPONENT_TOKEN_OWNER] — where to put the component token;
#   COMPONENTS_TOML    — the registry in the core jail (default /usr/local/etc/rustmad/components.toml);
#   MOSQUITTO_CONF     — the broker config in its jail (default /usr/local/etc/mosquitto/mosquitto.conf).
#
# Secrets (tokens, password) go into a jail only through stdin: never into argv or output.

_cjx() {
    _cj=$1
    shift
    as_root jexec "$_cj" "$@"
}

# _cput <jail> <path> <mode> [owner] < data — a file in the jail: a temporary file with a
# random name (mktemp, umask 077) next to the target, mode, owner, then mv.
# No predictable ".new": a link to a foreign file cannot catch the secret; until chmod the file
# is visible to root only.
_cput() {
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    _cjx "$1" sh -c 'umask 077; d=$1; mkdir -p "$(dirname "$d")" && t=$(mktemp "$d.XXXXXX") || exit 1; if cat > "$t" && chmod "$2" "$t" && { [ -z "$3" ] || chown "$3" "$t"; } && mv -f "$t" "$d"; then exit 0; fi; rm -f "$t"; exit 1' _ "$2" "$3" "${4:-}"
}

_components_toml() { echo "${COMPONENTS_TOML:-/usr/local/etc/rustmad/components.toml}"; }

_valid_component_id() { printf '%s' "$1" | grep -Eqx '[a-z][a-z0-9-]{0,31}'; }

# base_url: http(s)://, safe characters only (the string goes into TOML in quotes).
_valid_base_url() { printf '%s' "$1" | grep -Eqx 'https?://[A-Za-z0-9.:/_-]+'; }

# _drop_component <id> — the registry from stdin without the <id> entry; empty lines removed,
# entries separated by an empty line.
_drop_component() {
    awk -v id="$1" '
    function flush() { if (blk != "" && !skip) out = out (out == "" ? "" : "\n") blk; blk = ""; skip = 0 }
    /^\[\[component\]\]/ { flush() }
    /^[ \t]*$/ { next }
    { blk = blk $0 "\n"; if ($0 == "id = \"" id "\"") skip = 1 }
    END { flush(); printf "%s", out }'
}

# component_register <id> <base_url> — a new token; an entry in the core registry (640 root:rustmad);
# the token into the component file (600) if COMPONENT_JAIL is set. An old <id> entry is replaced.
component_register() {
    _valid_component_id "$1" || die 2 "component: bad id [$1]: must be [a-z][a-z0-9-]{0,31}"
    _valid_base_url "$2" || die 2 "component $1: bad base_url (needs http:// or https://, no quotes or spaces)"
    : "${CORE_JAIL:?CORE_JAIL — the core jail}"
    _tok=$(openssl rand -hex 32)
    printf '%s' "$_tok" | grep -Eqx '[0-9a-f]{64}' || die 1 "component $1: token not created (openssl rand)"
    _f=$(_components_toml)
    {
        _cjx "$CORE_JAIL" cat "$_f" 2>/dev/null | _drop_component "$1"
        printf '\n[[component]]\nid = "%s"\nbase_url = "%s"\ntoken = "%s"\n' "$1" "$2" "$_tok"
    } | _cput "$CORE_JAIL" "$_f" 640 root:rustmad || die 1 "component $1: core registry not written"
    if [ -n "${COMPONENT_JAIL:-}" ]; then
        : "${COMPONENT_TOKEN_FILE:?COMPONENT_TOKEN_FILE — the token file in the component jail}"
        printf '%s\n' "$_tok" | _cput "$COMPONENT_JAIL" "$COMPONENT_TOKEN_FILE" 600 "${COMPONENT_TOKEN_OWNER:-}" ||
            die 1 "component $1: token not written into $COMPONENT_JAIL"
    fi
    _tok=""
    log "component $1 ($2) is in the core registry; the token is in the component config (not printed)."
    log "The core reads the registry at start: restart rustmad (service rustmad restart)."
}

# component_unregister <id> — remove the entry from the core registry; clear the retained manifest
# (an empty retained message in rustmad/components/<id>/manifest from the broker jail).
component_unregister() {
    _valid_component_id "$1" || die 2 "component: bad id [$1]"
    : "${CORE_JAIL:?CORE_JAIL — the core jail}"
    _f=$(_components_toml)
    _cjx "$CORE_JAIL" cat "$_f" 2>/dev/null | _drop_component "$1" |
        _cput "$CORE_JAIL" "$_f" 640 root:rustmad || die 1 "component $1: core registry not written"
    if [ -n "${MQTT_JAIL:-}" ] && [ -n "${MQTT_PASSWORD:-}" ]; then
        # The password is in the mosquitto_pub settings file (XDG_CONFIG_HOME), not in argv.
        # shellcheck disable=SC2016 # sh inside the jail expands the variables
        printf '%s\n' "-u rustmad" "-P $MQTT_PASSWORD" | _cjx "$MQTT_JAIL" sh -c 'umask 077; d=$(mktemp -d) || exit 1; cat > "$d/mosquitto_pub"; XDG_CONFIG_HOME=$d mosquitto_pub -h 127.0.0.1 -r -n -t "$1"; rc=$?; rm -rf "$d"; exit $rc' _ "rustmad/components/$1/manifest" ||
            die 1 "component $1: retained manifest not cleared (mosquitto_pub)"
    else
        log "component $1: no MQTT_JAIL or password — the retained manifest is not cleared."
        log "Clear it by hand: mosquitto_pub -r -n -t rustmad/components/$1/manifest"
    fi
    log "component $1 removed from the core registry. Restart rustmad."
}

# mqtt_account <broker jail> — the user `rustmad` (password MQTT_PASSWORD) and the ACL
# `topic readwrite rustmad/#`; then `service mosquitto reload`. The broker is shared: foreign lines
# are not touched; only our own are added, and only once. Needs confirmation: MQTT_CONFIRMED=1
# (flag --mqtt-jail) or "yes" in the dialog.
mqtt_account() {
    _mj=$1
    if [ "${MQTT_CONFIRMED:-0}" != 1 ]; then
        ui_yesno "The MQTT broker in jail $_mj is shared. Add the rustmad account (rustmad/# topics only) and reload mosquitto?" no || {
            log "MQTT: broker not changed (no confirmation)."
            return 0
        }
    fi
    [ -n "${MQTT_PASSWORD:-}" ] || die 2 "MQTT: no password for the rustmad account"
    _mc=${MOSQUITTO_CONF:-/usr/local/etc/mosquitto/mosquitto.conf}
    _pf=$(_cjx "$_mj" sed -n 's/^password_file[[:space:]][[:space:]]*//p' "$_mc" | tail -n 1)
    _af=$(_cjx "$_mj" sed -n 's/^acl_file[[:space:]][[:space:]]*//p' "$_mc" | tail -n 1)
    [ -n "$_pf" ] && [ -n "$_af" ] ||
        die 1 "MQTT: no password_file or acl_file in $_mc; broker settings not changed"
    # The password goes through stdin into a temporary file in the jail; mosquitto_passwd -U hashes it there.
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    printf 'rustmad:%s\n' "$MQTT_PASSWORD" | _cjx "$_mj" sh -c 'umask 077; pf=$1; t=$(mktemp) || exit 1; n=$(mktemp "$pf.XXXXXX") || { rm -f "$t"; exit 1; }; cat > "$t" && mosquitto_passwd -U "$t" && chmod "$(stat -c %a "$pf" 2>/dev/null || stat -f %Lp "$pf")" "$n" && chown "$(stat -c %u:%g "$pf" 2>/dev/null || stat -f %u:%g "$pf")" "$n" && { grep -v "^rustmad:" "$pf"; cat "$t"; } > "$n" && mv -f "$n" "$pf"; rc=$?; rm -f "$t" "$n"; exit $rc' _ "$_pf" ||
        die 1 "MQTT: rustmad password not written"
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    _cjx "$_mj" sh -c 'grep -qx "user rustmad" "$1" || printf "\nuser rustmad\ntopic readwrite rustmad/#\n" >> "$1"' _ "$_af" ||
        die 1 "MQTT: ACL not written"
    _cjx "$_mj" service mosquitto reload >/dev/null || die 1 "MQTT: mosquitto not reloaded"
    log "MQTT: the rustmad account is ready (rustmad/# topics)."
}
