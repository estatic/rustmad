#!/bin/sh
# rustmad installer for FreeBSD. Run on a FreeBSD host from a clone of the repository:
#   sh installer/install.sh                 — install (bsddialog dialogs)
#   sh installer/install.sh add <svc>       — add a service
#   sh installer/install.sh remove <svc>    — remove a service created by the installer
#   sh installer/install.sh status          — services and addresses
# Flags: --lang=en|ru|pl|de --backend=sylve|jail|mock --services=a,b --yes --confirm=<svc> --no-reuse
#        --provider=external|local --provider-url=URL --provider-model=M --zeroclaw-url=URL
#        --mqtt-host=HOST — MQTT broker for components ([mqtt] in rustmad.toml);
#        --mqtt-jail=JAIL — Mosquitto broker jail: create the rustmad account without a question
#        --searxng-url=URL — web search: SearXNG ([web] in rustmad.toml); off — turn off
# Secrets only from the environment or a dialog: ZEROCLAW_TOKEN, MQTT_PASSWORD, the Sylve password (RUSTMAD_SYLVE_PASS_FILE).
# Exit codes: 0 — success; 1 — error; 2 — argument error; 3 — refused to protect data.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
INSTALLER_LIB=$HERE/lib
export INSTALLER_LIB
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"
. "$INSTALLER_LIB/deps.sh"
. "$INSTALLER_LIB/config.sh"
. "$INSTALLER_LIB/ui.sh"
. "$INSTALLER_LIB/components.sh"

DEPLOY=${RUSTMAD_DEPLOY:-$REPO/deploy}
CONF=${RUSTMAD_CONFIG:-$HOME/.config/rustmad/rustmad.toml}
FSTAB=${RUSTMAD_FSTAB:-/etc/fstab}

cmd=install
arg=""
opt_backend=""
opt_services=""
opt_confirm=""
opt_provider=""
opt_provider_url=""
opt_provider_model=""
opt_zeroclaw_url=""
opt_mqtt_host=""
opt_mqtt_jail=""
opt_reuse=1
UI_YES=0
for a; do
    case $a in
        --backend=*) opt_backend=${a#*=} ;;
        --services=*) opt_services=${a#*=} ;;
        --confirm=*) opt_confirm=${a#*=} ;;
        --provider=*) opt_provider=${a#*=} ;;
        --provider-url=*) opt_provider_url=${a#*=} ;;
        --provider-model=*) opt_provider_model=${a#*=} ;;
        --zeroclaw-url=*) opt_zeroclaw_url=${a#*=} ;;
        --mqtt-host=*) opt_mqtt_host=${a#*=} ;;
        --searxng-url=*) WEB_URL=${a#*=}; export WEB_URL ;;
        --mqtt-jail=*) opt_mqtt_jail=${a#*=} ;;
        --lang=*) UI_LANG=${a#*=}; export UI_LANG ;;
        --yes) UI_YES=1 ;;
        --no-reuse) opt_reuse=0 ;;
        install | add | remove | status) cmd=$a ;;
        -*) die 2 "unknown flag: $a" ;;
        *) [ -z "$arg" ] || die 2 "extra argument: $a"; arg=$a ;;
    esac
done
export UI_YES
[ -z "$opt_mqtt_jail" ] || [ -n "$opt_mqtt_host" ] || die 2 "--mqtt-jail needs --mqtt-host"

# Privilege prefix for the provision.sh templates (like as_root).
if [ -n "${RUSTMAD_AS_ROOT+x}" ]; then
    PROV_AS_ROOT=$RUSTMAD_AS_ROOT
elif [ "$(id -u)" = 0 ]; then
    PROV_AS_ROOT=""
else
    PROV_AS_ROOT=doas
fi

cleanup() { command -v sylve_cleanup >/dev/null 2>&1 && sylve_cleanup; return 0; }
trap cleanup EXIT
# ash does not run trap EXIT on a signal: the Sylve token must not stay in /tmp after Ctrl-C.
trap 'cleanup; exit 130' INT TERM

# --- backend
default=$(backend_default)
backend_select "${opt_backend:-$default}"
if [ "$BACKEND" = jail ] && [ "$default" = sylve ]; then
    log "Warning: Sylve is on this host. A jail of the jail backend will not be visible in Sylve."
    [ "$UI_YES" = 1 ] || [ "$cmd" = status ] || ui_msg "Warning: Sylve is on this host. A jail of the jail backend will not be visible in Sylve."
fi
if [ "$cmd" != status ] && [ -z "$opt_backend" ]; then
    ui_yesno "Deployment backend: $BACKEND. Continue?" yes || die 1 "cancelled"
fi

# svc_env <svc> — name of a new environment; svc_legacy <svc> — name of an existing service without the prefix.
svc_env() { env_name "$1"; }
svc_legacy() { case $1 in core) echo rustmad ;; *) echo "$1" ;; esac; }
svc_port() { case $1 in qdrant) echo 6333 ;; llm) echo 11434 ;; core) echo 8090 ;; maps) echo 8096 ;; *) echo 8080 ;; esac; }

# find_existing <svc> — name of a running or stopped environment of the service (own or legacy).
find_existing() {
    for _n in "$(svc_env "$1")" "$(svc_legacy "$1")"; do
        _st=$(backend_status "$_n") || exit 1
        [ "$_st" = absent ] || { echo "$_n"; return 0; }
    done
    return 0
}

# addr_of <env> — IPv4 of the environment; not IPv4 (ifconfig output from the jail) — error.
addr_of() {
    _a=$(backend_addr "$1") || exit 1
    case $_a in
        "" | *[!0-9.]*) die 1 "environment $1: bad address [$_a]" ;;
    esac
    echo "$_a"
}

# provision <template> [VAR=value...] — the template deploy/<template>/freebsd/provision.sh in the environment $ENV_NAME.
# Clean environment (env -i): installer secrets do not reach the build of third-party crates.
provision() {
    _t=$1
    shift
    _j=$(backend_jail "$ENV_NAME") || exit 1
    env -i PATH="$PATH" HOME="${HOME:-/}" JAIL="$_j" REPO="$REPO" AS_ROOT="$PROV_AS_ROOT" "$@" \
        sh "$DEPLOY/$_t/freebsd/provision.sh" || die 1 "template $_t failed in $ENV_NAME"
}

# Shared library: nullfs ro of the core library into the shared folder of OUR Kiwix jail.
# No /etc/fstab lines: a path inside the jail can be swapped for a link, and fstab
# mounts without checks and stops the boot on failure. At boot
# rc.d/rustmad_shares mounts (before the jails, with a realpath check) from the journal $STATE/shares:
# "<core> <kiwix> <source> <destination> nullfs ro,late 0 0".
STATE=${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}
RCD=${RUSTMAD_RCD:-/usr/local/etc/rc.d}
LIBEXEC=${RUSTMAD_LIBEXEC:-/usr/local/libexec}

# _no_link <path> — a folder with no links in the path (realpath matches).
_no_link() { [ "$(as_root realpath "$1" 2>/dev/null)" = "$1" ]; }

share_library() {
    _c=$(backend_root "$1") || exit 1
    _k=$(backend_root "$2") || exit 1
    _src=$_c/var/db/rustmad/library
    _dst=$_k/var/db/kiwix/shared
    _line="$_src $_dst nullfs ro,late 0 0"
    grep -qxF "$1 $2 $_line" "$STATE/shares" 2>/dev/null && return 0
    if ! _no_link "$_src" || ! _no_link "$_dst"; then
        log "shared library not mounted: a link in the path $_src or $_dst"
        return 0
    fi
    as_root mount -t nullfs -o ro "$_src" "$_dst" || { log "shared library not mounted: mount nullfs failed"; return 0; }
    as_root mkdir -p "$STATE"
    printf '%s %s %s\n' "$1" "$2" "$_line" | as_root tee -a "$STATE/shares" >/dev/null
    # Mount at boot: a host script, before the jails start.
    as_root mkdir -p "$RCD" "$LIBEXEC"
    as_root install -m 555 "$REPO/deploy/host/rustmad-shares.sh" "$LIBEXEC/rustmad-shares.sh"
    as_root install -m 555 "$REPO/deploy/host/rc.d/rustmad_shares" "$RCD/rustmad_shares"
    as_root sysrc rustmad_shares_enable=YES >/dev/null
}

# unshare_library <env> — remove the mounts involving the environment, and the journal lines.
# An /etc/fstab line of older versions (if any) is removed too — by exact match.
unshare_library() {
    [ -f "$STATE/shares" ] || return 0
    grep -E "^([^ ]+ )?$1 " "$STATE/shares" | while read -r _a _b _line; do
        set -f
        # shellcheck disable=SC2086 # the line is space-separated fields
        set -- $_line
        set +f
        as_root umount "$2" 2>/dev/null || true
        # shellcheck disable=SC2016 # the inner sh expands $1 and $2
        as_root sh -c 'if grep -qxF "$1" "$2"; then { grep -vxF "$1" "$2" || [ $? = 1 ]; } > "$2.new" && mv "$2.new" "$2"; fi' _ "$_line" "$FSTAB"
        # shellcheck disable=SC2016
        as_root sh -c '{ grep -vxF "$1" "$2" || [ $? = 1 ]; } > "$2.new" && mv "$2.new" "$2"' _ "$_a $_b $_line" "$STATE/shares"
    done
}

do_status() {
    for _s in $SERVICES; do
        _n=$(find_existing "$_s") || exit 1
        if [ -z "$_n" ]; then
            printf '%-12s none\n' "$_s"
        else
            _st=$(backend_status "$_n") || exit 1
            _a=""
            [ "$_st" = running ] && { _a=$(addr_of "$_n") || exit 1; }
            printf '%-12s %-20s %-8s %s\n' "$_s" "$_n" "$_st" "$_a"
        fi
    done
}

do_remove() {
    [ -n "$arg" ] || die 2 "remove: name a service"
    deps_order "$arg" >/dev/null
    if [ "$UI_YES" = 1 ]; then
        [ "$opt_confirm" = "$arg" ] || die 2 "remove: --yes needs --confirm=$arg"
    else
        _c=$(ui_input "Remove the service $arg with its data? Type the service name to confirm." "")
        [ "$_c" = "$arg" ] || die 2 "remove: the confirmation does not match"
    fi
    _e=$(svc_env "$arg")
    backend_guard "$_e"
    case $arg in kiwix | core) unshare_library "$_e" ;; esac
    backend_destroy "$_e"
    log "service $arg ($_e) removed"
}

do_install() {
    # The first question is the application language (for `add` — the previous one from rustmad.toml).
    if [ "$cmd" = install ]; then
        UI_LANG=$(ui_lang) || die 1 "cancelled"
        export UI_LANG
    fi
    if [ -n "$opt_services" ]; then
        _sel=$opt_services
    elif [ "$cmd" = add ]; then
        [ -n "$arg" ] || die 2 "add: name a service"
        _sel=$arg
    else
        _sel=$(ui_checklist "Select services:" \
            qdrant "vector database (the core needs it)" on \
            kiwix "Kiwix: ZIM reading" on \
            sausagewiki "wiki" on \
            core "rustmad-core + nginx" on \
            maps "offline maps (needs an MQTT broker)" off \
            llm "local LLM (ollama)" off)
    fi
    [ "$opt_provider" = local ] && _sel="$_sel llm"
    [ -n "$(printf '%s' "$_sel" | tr -d ' ,')" ] || die 2 "no service selected"
    _order=$(deps_order "$_sel") || exit 2
    # Components need the user's existing MQTT broker: refuse before any jail is created.
    case " $_order " in
        *" maps "*)
            [ -n "${opt_mqtt_host:-$(_toml_sec_get "$CONF" mqtt host)}" ] ||
                die 2 "maps needs an MQTT broker: give --mqtt-host"
            ;;
    esac
    case " $_order " in
        *" core "*)
            if [ "$opt_provider" != local ] && [ -z "$opt_provider_url" ]; then
                case " $_order " in *" llm "*) opt_provider=local ;; esac
            fi
            if [ "$opt_provider" != local ] && [ -z "$opt_provider_url" ]; then
                opt_provider_url=$(ui_input "LLM provider URL (OpenAI-compatible):" "")
                [ -n "$opt_provider_url" ] || die 2 "--provider-url or --provider=local is required"
            fi
            ;;
    esac

    REPORT=""
    for _s in $_order; do
        _ex=$(find_existing "$_s") || exit 1
        # --no-reuse: only our own environment rustmad-<svc> counts as existing.
        [ "$opt_reuse" = 0 ] && [ "$_ex" != "$(svc_env "$_s")" ] && _ex=""
        if [ -n "$_ex" ] && ui_yesno "The service $_s already exists ($_ex). Reuse it?" yes; then
            ENV_NAME=$_ex
            _new=0
        else
            ENV_NAME=$(svc_env "$_s")
            [ "$(backend_status "$ENV_NAME")" = absent ] || die 1 "environment $ENV_NAME already exists: remove it or reuse it"
            # The core build and the LLM model do not fit into the Sylve 2 GiB limit — no limits.
            case $_s in core | llm) SYLVE_LIMITS=false ;; *) SYLVE_LIMITS=true ;; esac
            export SYLVE_LIMITS
            backend_create "$ENV_NAME"
            backend_start "$ENV_NAME"
            _new=1
        fi
        _addr=$(addr_of "$ENV_NAME") || exit 1
        eval "ADDR_$_s=\$_addr; ENV_$_s=\$ENV_NAME; NEW_$_s=\$_new"
        case $_s in
            qdrant | llm | kiwix) [ "$_new" = 1 ] && provision "$_s" ;;
            sausagewiki) [ "$_new" = 1 ] && provision sausagewiki WIKI_ADDR="$_addr" ;;
            core) [ "$_new" = 1 ] && install_core ;;
            maps) [ "$_new" = 1 ] && install_maps ;;
        esac
        REPORT="$REPORT$(printf '%-12s %-20s %s:%s %s' "$_s" "$ENV_NAME" "$_addr" "$(svc_port "$_s")" "$([ "$_new" = 1 ] && echo created || echo reused)")
"
    done
    report
}

# install_core — rustmad.toml (master copy for the user, 600), the core, nginx, the shared library.
# shellcheck disable=SC2034 # config_write (lib/config.sh) reads the address variables
install_core() {
    QDRANT_URL=http://${ADDR_qdrant:?}:6333
    KIWIX_URL=""
    WIKI_URL=""
    _kv=$(find_existing kiwix) || exit 1
    [ -n "$_kv" ] && { _ka=$(addr_of "$_kv") || exit 1; KIWIX_URL=http://$_ka:8080; }
    _wv=$(find_existing sausagewiki) || exit 1
    [ -n "$_wv" ] && { _wa=$(addr_of "$_wv") || exit 1; WIKI_URL=http://$_wa:8080; }
    if [ "$opt_provider" = local ]; then
        PROVIDER_URL=http://${ADDR_llm:?}:11434
    else
        PROVIDER_URL=$opt_provider_url
    fi
    PROVIDER_MODEL=${opt_provider_model:-qwen3:8b}
    EMBED_MODEL=nomic-embed-text
    ZEROCLAW_URL=$opt_zeroclaw_url
    # The token is a shell variable without export: config_write sees it, child processes do not.
    _zt=${ZEROCLAW_TOKEN:-}
    unset ZEROCLAW_TOKEN
    if [ -n "$ZEROCLAW_URL" ] && [ -z "$_zt" ]; then
        _zt=$(ui_password "ZeroClaw token (empty — no assistant):")
    fi
    ZEROCLAW_TOKEN=$_zt
    mqtt_setup
    mkdir -p "$(dirname "$CONF")"
    config_write "$CONF"
    provision rustmad-core CORE_TOML="$CONF"
    provision proxy KIWIX_ADDR="${_ka:-127.0.0.1}" WIKI_ADDR="${_wa:-127.0.0.1}"
    # The library goes only into our own Kiwix jail (installer journal). A previous working
    # Kiwix is not touched: an fstab line with a foreign path could stop the host boot.
    if [ -n "$_kv" ] && [ "$_kv" = "$(svc_env kiwix)" ] &&
        grep -qxF "$_kv" "$STATE/created" 2>/dev/null; then
        share_library "$ENV_NAME" "$_kv"
    fi
    return 0
}

# _toml_q <text> — a TOML basic string (backslash and quote escaped).
_toml_q() { printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"; }

# install_maps — the maps component jail: maps.toml (MQTT, token file), the template, the core
# registry entry (component_register writes the token into the maps jail), start, core restart.
install_maps() {
    [ -n "${MQTT_HOST:-}" ] && [ -n "${MQTT_PASSWORD:-}" ] || mqtt_setup
    [ -n "${MQTT_HOST:-}" ] || die 2 "maps needs an MQTT broker: give --mqtt-host"
    _cv=$(find_existing core) || exit 1
    [ -n "$_cv" ] || die 1 "maps: install the core first"
    _ma=$(addr_of "$ENV_NAME") || exit 1
    _mt=$(mktemp) || die 1 "maps: mktemp"
    chmod 600 "$_mt"
    {
        echo "# rustmad-maps — written by installer/install.sh."
        echo 'listen = "0.0.0.0:8096"'
        echo "base_url = \"http://$_ma:8096\""
        echo 'token_file = "/usr/local/etc/rustmad/maps.token"'
        echo 'dir = "/var/db/rustmad-maps"'
        echo 'versatiles = "/usr/local/bin/versatiles"'
        echo
        echo '[mqtt]'
        echo "host = $(_toml_q "$MQTT_HOST")"
        echo "port = ${MQTT_PORT:-1883}"
        echo 'user = "rustmad"'
        echo "password = $(_toml_q "$MQTT_PASSWORD")"
    } > "$_mt"
    provision rustmad-maps MAPS_TOML="$_mt"
    rm -f "$_mt"
    CORE_JAIL=$(backend_jail "$_cv") || exit 1
    COMPONENT_JAIL=$(backend_jail "$ENV_NAME") || exit 1
    # shellcheck disable=SC2034 # component_register (lib/components.sh) reads them
    COMPONENT_TOKEN_FILE=/usr/local/etc/rustmad/maps.token
    # shellcheck disable=SC2034
    COMPONENT_TOKEN_OWNER=rustmad
    component_register maps "http://$_ma:8096"
    _cjx "$COMPONENT_JAIL" service rustmad_maps start || die 1 "maps: the service did not start"
    _cjx "$CORE_JAIL" service rustmad restart || log "restart rustmad by hand: service rustmad restart"
    log "maps: open Maps in rustmad, press \"Update catalog\", pick regions, download."
}

# mqtt_setup — MQTT broker for components (--mqtt-host). Password: MQTT_PASSWORD, the previous one
# from rustmad.toml, a dialog (no echo) or a new one. The broker account — only with --mqtt-jail
# or a "yes" in the dialog (the broker is shared: lib/components.sh, mqtt_account).
# shellcheck disable=SC2034 # config_write (lib/config.sh) reads MQTT_HOST, MQTT_PORT
mqtt_setup() {
    # No flag — the previous host from rustmad.toml: a re-install does not erase [mqtt].
    MQTT_HOST=${opt_mqtt_host:-$(_toml_sec_get "$CONF" mqtt host)}
    [ -n "$MQTT_HOST" ] || return 0
    MQTT_PORT=$(sed -n '/^\[mqtt\]$/,/^\[/s/^port = \([0-9][0-9]*\)$/\1/p' "$CONF" 2>/dev/null)
    _mp=${MQTT_PASSWORD:-}
    unset MQTT_PASSWORD
    [ -n "$_mp" ] || _mp=$(_toml_sec_get "$CONF" mqtt password)
    [ -n "$_mp" ] || _mp=$(ui_password "Password of the rustmad MQTT account (empty — create a new one):")
    [ -n "$_mp" ] || _mp=$(openssl rand -hex 24)
    MQTT_PASSWORD=$_mp
    if [ -n "$opt_mqtt_jail" ]; then
        MQTT_CONFIRMED=1
        mqtt_account "$opt_mqtt_jail"
    else
        MQTT_CONFIRMED=0
        _mj=$(ui_input "Mosquitto broker jail (empty — do not change the broker):" "")
        [ -z "$_mj" ] || mqtt_account "$_mj"
    fi
}

report() {
    _core=${ADDR_core:-}
    printf '\nDone. Services:\n%s' "$REPORT"
    if [ -n "$_core" ]; then
        printf '\nOpen: https://rustmad.home  https://kiwix.home  https://wiki.home\n'
        printf 'DNS: A records rustmad.home, kiwix.home, wiki.home → %s\n' "$_core"
        printf 'Configuration and tokens: %s (mode 600; values are not printed)\n' "$CONF"
    fi
}

case $cmd in
    status) do_status ;;
    remove) do_remove ;;
    install | add) do_install ;;
esac
