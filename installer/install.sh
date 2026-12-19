#!/bin/sh
# rustmad installer for FreeBSD. Run on a FreeBSD host from a clone of the repository:
#   sh installer/install.sh                 — install (bsddialog dialogs)
#   sh installer/install.sh add <svc>       — add a service
#   sh installer/install.sh remove <svc>    — remove a service created by the installer
#   sh installer/install.sh status          — services and addresses
# Flags: --lang=en|ru|pl|de --backend=sylve|jail|mock --services=a,b --yes --confirm=<svc> --no-reuse
#        --provider=external|local --provider-url=URL --provider-model=M --zeroclaw-url=URL
#        --sync-peer-file=FILE — node sync: a paired node (peer.json from `rustmad-sync pair`);
#        --mqtt-host=HOST — MQTT broker for components ([mqtt] in rustmad.toml);
#        --mqtt-jail=JAIL — Mosquitto broker jail: create the rustmad account without a question
#        --searxng-url=URL — web search: SearXNG ([web] in rustmad.toml); off — turn off
#        --index=disk|qdrant — search index; a change on an existing core starts a migration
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
. "$INSTALLER_LIB/zeroclaw.sh"
. "$INSTALLER_LIB/answers.sh"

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
opt_sync_peer_file=""
opt_mqtt_jail=""
opt_index=""
opt_reuse=1
opt_answers=""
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
        --sync-peer-file=*) opt_sync_peer_file=${a#*=} ;;
        --searxng-url=*) WEB_URL=${a#*=}; export WEB_URL ;;
        --mqtt-jail=*) opt_mqtt_jail=${a#*=} ;;
        --index=*) opt_index=${a#*=} ;;
        --lang=*) UI_LANG=${a#*=}; export UI_LANG ;;
        --yes) UI_YES=1 ;;
        --no-reuse) opt_reuse=0 ;;
        --answers=*) opt_answers=${a#*=} ;;
        install | add | remove | status) cmd=$a ;;
        -*) die 2 "unknown flag: $a" ;;
        *) [ -z "$arg" ] || die 2 "extra argument: $a"; arg=$a ;;
    esac
done
export UI_YES
# shellcheck disable=SC2034 # answers_load sets the options the install reads
[ -z "$opt_answers" ] || answers_load "$opt_answers"
[ -z "$opt_mqtt_jail" ] || [ -n "$opt_mqtt_host" ] || die 2 "--mqtt-jail needs --mqtt-host"
case $opt_index in "" | disk | qdrant) ;; *) die 2 "--index: disk or qdrant, not $opt_index" ;; esac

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
svc_port() { case $1 in qdrant) echo 6333 ;; llm) echo 11434 ;; mqtt) echo 1883 ;; core) echo 8090 ;; fetch) echo 8097 ;; maps) echo 8096 ;; mesh | sync) echo 8098 ;; *) echo 8080 ;; esac; }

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
    # OS image: local sources (package repository, prebuilt binaries) and the jail root.
    _jr=$(backend_root "$ENV_NAME") || exit 1
    env -i PATH="$PATH" HOME="${HOME:-/}" JAIL="$_j" REPO="$REPO" AS_ROOT="$PROV_AS_ROOT" \
        JAIL_ROOT="$_jr" RUSTMAD_PKG_REPO="${RUSTMAD_PKG_REPO:-}" \
        RUSTMAD_PREBUILT_DIR="${RUSTMAD_PREBUILT_DIR:-}" "$@" \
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
    _share_journal "$1" "$2" "$_line"
}

# share_models <llm env> <core env> — the llama.cpp model folders, read only, into the core
# jail (Status: "waiting for a model"). Not mounted (only a log line) on a link in a path.
share_models() {
    _l=$(backend_root "$1") || exit 1
    _c=$(backend_root "$2") || exit 1
    _src=$_l/var/db/rustmad-llm/models
    _dst=$_c$MODELS_DIR
    _line="$_src $_dst nullfs ro,late 0 0"
    grep -qxF "$1 $2 $_line" "$STATE/shares" 2>/dev/null && return 0
    _cjx "$(backend_jail "$2")" install -d -o root -m 755 "$MODELS_DIR" ||
        { log "models not shared: the mount point in the core jail was not created"; return 0; }
    if ! _no_link "$_src" || ! _no_link "$_dst"; then
        log "models not shared: a link in the path $_src or $_dst"
        return 0
    fi
    # mount -p before the mount, in a file: BSD awk refuses a newline in -v.
    _before=$(mktemp) || die 1 "models: mktemp failed"
    as_root mount -p > "$_before"
    as_root mount -t nullfs -o ro "$_src" "$_dst" || { rm -f "$_before"; log "models not shared: mount nullfs failed"; return 0; }
    if ! as_root mount -p | awk -v s="$_src" -v d="$_dst" '$1 == s && $2 == d { f = 1 } END { exit !f }'; then
        # A path changed during the mount. Unmount every entry this call added (mount -p
        # before and after: the source or the target may have resolved elsewhere), then
        # check again: no new mount may stay.
        _new=$(as_root mount -p | awk 'FILENAME == ARGV[1] { old[$0] = 1; next } !($0 in old) { print $2 }' "$_before" -)
        printf '%s\n' "$_new" | while IFS= read -r _m; do [ -z "$_m" ] || as_root umount "$_m" 2>/dev/null; done
        _left=$(as_root mount -p | awk 'FILENAME == ARGV[1] { old[$0] = 1; next } !($0 in old)' "$_before" -)
        rm -f "$_before"
        [ -z "$_left" ] || die 1 "models: a misplaced mount stays ($_left); unmount it by hand (mount -p)"
        log "models not shared: the mount does not match $_src -> $_dst (a path changed during the mount)"
        return 0
    fi
    rm -f "$_before"
    _share_journal "$1" "$2" "$_line"
}

# _share_journal <env a> <env b> <line> — the journal line and the boot script that mounts it
# (a host script, before the jails start).
_share_journal() {
    as_root mkdir -p "$STATE"
    printf '%s %s %s\n' "$1" "$2" "$3" | as_root tee -a "$STATE/shares" >/dev/null
    as_root mkdir -p "$RCD" "$LIBEXEC"
    as_root install -m 555 "$REPO/deploy/host/rustmad-shares.sh" "$LIBEXEC/rustmad-shares.sh"
    as_root install -m 555 "$REPO/deploy/host/rc.d/rustmad_shares" "$RCD/rustmad_shares"
    as_root sysrc rustmad_shares_enable=YES >/dev/null
}

# share_rw <component env> <fetch env> <component id> <folder> — nullfs rw of one download
# folder of the component (<folder>, inside its jail) into the download queue jail at
# /var/db/rustmad-fetch/data/<component id>/<last part of folder>, so the queue writes there
# with the same relative paths as in the other modes. The mount points belong to root (the
# service cannot swap them for links); after the mount, `mount -p` must show exactly this
# pair. A failure is a hard error (downloads need the share).
share_rw() {
    _share_mount "$1" "$2" "$4" "/var/db/rustmad-fetch/data/$3" "$3"
    log "$3: its download folder is shared with the queue (nullfs rw)"
}

# _share_mount <source env> <target env> <source folder> <target parent> <label> — nullfs rw
# of <source folder> into the target jail at <target parent>/<last part of source folder>.
# The mount points belong to root; after the mount, `mount -p` must show exactly this pair.
# The journal line keeps it over reboots. A failure is a hard error.
_share_mount() {
    _c=$(backend_root "$1") || exit 1
    _f=$(backend_root "$2") || exit 1
    _in=$4
    _mp=$_in/$(basename "$3")
    _src=$_c$3
    _dst=$_f$_mp
    _line="$_src $_dst nullfs rw,late 0 0"
    grep -qxF "$1 $2 $_line" "$STATE/shares" 2>/dev/null && return 0
    _cjx "$(backend_jail "$2")" install -d -o root -m 755 "$_in" "$_mp" ||
        die 1 "share $5: the mount point in the jail $2 was not created"
    if ! _no_link "$_src" || ! _no_link "$_dst"; then
        die 1 "share $5: a link in the path $_src or $_dst"
    fi
    as_root mount -t nullfs -o rw "$_src" "$_dst" || die 1 "share $5: mount nullfs failed"
    if ! as_root mount -p | awk -v s="$_src" -v d="$_dst" '$1 == s && $2 == d { f = 1 } END { exit !f }'; then
        as_root umount "$_dst" 2>/dev/null
        die 1 "share $5: the mount does not match $_src -> $_dst (a path changed during the mount)"
    fi
    _share_journal "$1" "$2" "$_line"
}

# unshare_library <env> — remove the mounts involving the environment, and the journal lines.
# An /etc/fstab line of older versions (if any) is removed too — by exact match.
unshare_library() {
    [ -f "$STATE/shares" ] || return 0
    # Read from a file, not a pipe: a `die` below must stop the installer, not a subshell.
    _lines=$(mktemp) || die 1 "unshare: mktemp"
    grep -E "^([^ ]+ )?$1 " "$STATE/shares" > "$_lines" || true
    while read -r _a _b _line; do
        set -f
        # shellcheck disable=SC2086 # the line is space-separated fields
        set -- $_line
        set +f
        as_root umount "$2" 2>/dev/null || true
        # An rw share that stays mounted would be deleted with the jail: stop here.
        if as_root mount -p | awk -v d="$2" '$2 == d { f = 1 } END { exit !f }'; then
            as_root umount -f "$2" 2>/dev/null || true
            if as_root mount -p | awk -v d="$2" '$2 == d { f = 1 } END { exit !f }'; then
                die 1 "share $2 is still mounted: not removing the environment (umount it by hand)"
            fi
        fi
        # shellcheck disable=SC2016 # the inner sh expands $1 and $2
        as_root sh -c 'if grep -qxF "$1" "$2"; then { grep -vxF "$1" "$2" || [ $? = 1 ]; } > "$2.new" && mv "$2.new" "$2"; fi' _ "$_line" "$FSTAB"
        # shellcheck disable=SC2016
        as_root sh -c '{ grep -vxF "$1" "$2" || [ $? = 1 ]; } > "$2.new" && mv "$2.new" "$2"' _ "$_a $_b $_line" "$STATE/shares"
    done < "$_lines"
    rm -f "$_lines"
}

# The core config inside the core environment (the core template installs it there).
LIVE_CONF=/usr/local/etc/rustmad/rustmad.toml

# _conf_index <file> — [index] backend of a config on this host; no [index] backend — qdrant
# (the core default). No file — exit 1.
_conf_index() {
    [ -n "$1" ] && [ -f "$1" ] || return 1
    _b=$(sed -n '/^\[index\]$/,/^\[/s/^backend = "\(.*\)"$/\1/p' "$1")
    echo "${_b:-qdrant}"
}

# core_running — the core environment when it runs; "" otherwise.
core_running() {
    _ce=$(find_existing core) || exit 1
    [ -n "$_ce" ] && [ "$(backend_status "$_ce")" = running ] && echo "$_ce"
    return 0
}

# _live_index <env> — [index] backend of the config inside the core jail. Read inside the jail
# (jexec): a link in the jail resolves in the jail and cannot reach a host file.
_live_index() {
    # shellcheck disable=SC2016 # the inner sh expands $1 and $b
    backend_exec "$1" sh -c '[ -f "$1" ] || exit 3; b=$(sed -n "/^\[index\]\$/,/^\[/s/^backend = \"\(.*\)\"\$/\1/p" "$1"); echo "${b:-qdrant}"' _ "$LIVE_CONF"
}

# current_index — index of the installed core (the config in the running core jail, else the
# master copy); "" — none.
current_index() {
    _ce=$(core_running) || exit 1
    if [ -n "$_ce" ]; then
        _i=$(_live_index "$_ce") || _i=""
        [ -n "$_i" ] && { echo "$_i"; return 0; }
    fi
    _conf_index "$CONF" || true
}

# choose_index — INDEX from --index, else (with --yes) the current one or disk, else a dialog.
choose_index() {
    CUR_INDEX=$(current_index) || exit 1
    if [ -n "$opt_index" ]; then
        INDEX=$opt_index
    elif [ "$UI_YES" = 1 ]; then
        INDEX=${CUR_INDEX:-disk}
    else
        INDEX=$(ui_menu "Search index:" "${CUR_INDEX:-disk}" \
            disk "on disk: low memory, slower search (default)" \
            qdrant "Qdrant: fast search, needs several GB of RAM") || die 1 "cancelled"
    fi
    export INDEX
}

# _set_qdrant_url <env> <url> — replace qdrant_url in the config inside the core jail, in place
# (owner and mode stay). Runs inside the jail: a link cannot redirect the write to the host.
_set_qdrant_url() {
    # shellcheck disable=SC2016 # the inner sh expands $1 and $2
    backend_exec "$1" sh -c 'sed "s|^qdrant_url = .*|qdrant_url = \"$2\"|" "$1" > "$1.new" && cat "$1.new" > "$1" && rm -f "$1.new"' _ "$LIVE_CONF" "$2"
}

# start_migration <core env> — move the index of a running core to $INDEX, detached: a migration
# of millions of points takes days. migrate-index --switch writes [index] backend only after the
# quality gate passes; then the core restarts. Log: /var/db/rustmad/migrate.log in the core jail.
start_migration() {
    case $INDEX in
        disk) _dir=--from-qdrant ;;
        qdrant)
            _dir=--to-qdrant
            _qu=http://${ADDR_qdrant:?}:6333
            _set_qdrant_url "$1" "$_qu"
            # The master copy is the user's own file on this host.
            if [ -f "$CONF" ]; then
                sed "s|^qdrant_url = .*|qdrant_url = \"$_qu\"|" "$CONF" > "$CONF.new" && cat "$CONF.new" > "$CONF" && rm -f "$CONF.new"
            fi
            ;;
    esac
    _m="su -m rustmad -c 'rustmad-core migrate-index $_dir --switch $LIVE_CONF'"
    if [ "$INDEX" = qdrant ]; then
        # The core on the disk index holds its redb databases open (one process each): stop
        # it for the migration; it starts on Qdrant after a switch, else on the disk index.
        _m="service rustmad stop; $_m; service rustmad start"
    else
        # The core keeps serving from Qdrant meanwhile; restart after the switch.
        _m="$_m && service rustmad restart"
    fi
    backend_exec "$1" daemon -o /var/db/rustmad/migrate.log sh -c "$_m"
    REPORT="$REPORT$(printf '%-12s migration started (%s -> %s); log /var/db/rustmad/migrate.log in %s' index "$CUR_INDEX" "$INDEX" "$1")
"
    MIGRATING=1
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
    _i=$(current_index) || exit 1
    printf '%-12s %s\n' index "${_i:-none}"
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
    case $arg in kiwix | core | fetch | maps | llm | sync) unshare_library "$_e" ;; esac
    [ "$arg" = sync ] && sync_proxy_close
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
            qdrant "vector database (only for the Qdrant search index)" off \
            kiwix "Kiwix: ZIM reading" on \
            sausagewiki "wiki" on \
            core "rustmad-core + nginx" on \
            maps "offline maps (needs an MQTT broker)" off \
            mesh "mesh BBS: answers over Meshtastic" off \
            mqtt "MQTT broker for components (when you have none)" off \
            assistant "assistant (ZeroClaw; OS image only)" off \
            llm "local LLM (ollama, or llama.cpp in the OS image)" off)
    fi
    [ "$opt_provider" = local ] && _sel="$_sel llm"
    # A paired home node (first boot): the sync jail takes its peer file.
    [ -n "$opt_sync_peer_file" ] && _sel="$_sel sync"
    [ -n "$(printf '%s' "$_sel" | tr -d ' ,')" ] || die 2 "no service selected"
    INDEX=""
    MIGRATING=0
    case " $(printf '%s' "$_sel" | tr ',' ' ') " in
        *" core "*) choose_index ;;
    esac
    MQTT_EXTERNAL=${opt_mqtt_host:-$(_toml_sec_get "$CONF" mqtt host)}
    _order=$(deps_order "$_sel") || exit 2
    # Components need the user's existing MQTT broker: refuse before any jail is created.
    case " $_order " in
        *" mqtt "*) ;;
        *" maps "* | *" fetch "*)
            [ -n "$MQTT_EXTERNAL" ] ||
                die 2 "maps needs an MQTT broker: give --mqtt-host"
            ;;
    esac
    # The mesh BBS asks for the node address before any jail is created.
    case " $_order " in
        *" mesh "*)
            MESH_NODE_URL=${MESH_NODE_URL:-$(ui_input "HTTP address of your Meshtastic node:" "http://meshtastic.local")}
            _valid_base_url "$MESH_NODE_URL" ||
                die 2 "mesh: bad node address (needs http:// or https://, no quotes or spaces)"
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
        # Our own half-made environment (the last run stopped in its setup): make it again.
        if [ -n "$_ex" ] && [ "$_ex" = "$(svc_env "$_s")" ] && backend_is_pending "$_ex"; then
            log "service $_s: $_ex is half-made (the last install stopped): it is made again"
            # The components are registered in the core (its registry goes with it): they
            # are made again after it (they come later in the order).
            if [ "$_s" = core ]; then
                for _d in fetch maps mesh sync assistant; do
                    _de=$(svc_env "$_d")
                    [ "$(backend_status "$_de")" = absent ] || backend_pending "$_de"
                done
            fi
            case $_s in kiwix | core | fetch | maps | llm | sync) unshare_library "$_ex" ;; esac
            backend_destroy "$_ex"
            _ex=""
        fi
        if [ -n "$_ex" ] && ui_yesno "The service $_s already exists ($_ex). Reuse it?" yes; then
            ENV_NAME=$_ex
            _new=0
        else
            ENV_NAME=$(svc_env "$_s")
            [ "$(backend_status "$ENV_NAME")" = absent ] || die 1 "environment $ENV_NAME already exists: remove it or reuse it"
            # The core build and the LLM model do not fit into the Sylve 2 GiB limit — no limits.
            case $_s in core | llm) SYLVE_LIMITS=false ;; *) SYLVE_LIMITS=true ;; esac
            export SYLVE_LIMITS
            backend_pending "$ENV_NAME"
            backend_create "$ENV_NAME"
            backend_start "$ENV_NAME"
            _new=1
        fi
        _addr=$(addr_of "$ENV_NAME") || exit 1
        eval "ADDR_$_s=\$_addr; ENV_$_s=\$ENV_NAME; NEW_$_s=\$_new"
        case $_s in
            qdrant | kiwix) [ "$_new" = 1 ] && provision "$_s" ;;
            llm) [ "$_new" = 1 ] && provision llm LLM_ENGINE="${RUSTMAD_LLM_ENGINE:-ollama}" ;;
            mqtt)
                [ "$_new" = 1 ] && provision mqtt
                # The components use this broker; mqtt_setup adds the rustmad account in it.
                opt_mqtt_host=$_addr
                opt_mqtt_jail=$(backend_jail "$ENV_NAME") || exit 1
                ;;
            sausagewiki) [ "$_new" = 1 ] && provision sausagewiki WIKI_ADDR="$_addr" ;;
            core)
                if [ "$_new" = 1 ]; then
                    install_core
                elif [ -n "$CUR_INDEX" ] && [ "$INDEX" != "$CUR_INDEX" ]; then
                    start_migration "$ENV_NAME"
                fi
                ;;
            fetch) [ "$_new" = 1 ] && install_fetch ;;
            assistant) [ "$_new" = 1 ] && install_assistant ;;
            maps) [ "$_new" = 1 ] && install_maps ;;
            mesh) [ "$_new" = 1 ] && install_mesh ;;
            sync) [ "$_new" = 1 ] && install_sync ;;
        esac
        [ "$_new" = 1 ] && backend_ready "$ENV_NAME"
        REPORT="$REPORT$(printf '%-12s %-20s %s:%s %s' "$_s" "$ENV_NAME" "$_addr" "$(svc_port "$_s")" "$([ "$_new" = 1 ] && echo created || echo reused)")
"
    done
    if [ -n "$INDEX" ] && [ "$MIGRATING" = 0 ]; then
        REPORT="$REPORT$(printf '%-12s %s' index "$INDEX")
"
    fi
    if [ "$INDEX" = disk ]; then
        _qe=$(find_existing qdrant) || exit 1
        [ -n "$_qe" ] && REPORT="$REPORT$(printf '%-12s %-20s unused (index = disk); remove with: install.sh remove qdrant' qdrant "$_qe")
"
    fi
    report
}

# install_core — rustmad.toml (master copy for the user, 600), the core, nginx, the shared library.
# shellcheck disable=SC2034 # config_write (lib/config.sh) reads the address variables
install_core() {
    # The config needs qdrant_url also with the disk index (unused then).
    if [ -n "${ADDR_qdrant:-}" ]; then
        QDRANT_URL=http://$ADDR_qdrant:6333
    else
        QDRANT_URL=$(_toml_get "$CONF" qdrant_url)
        QDRANT_URL=${QDRANT_URL:-http://localhost:6333}
    fi
    INDEX_BACKEND=$INDEX
    KIWIX_URL=""
    WIKI_URL=""
    _kv=$(find_existing kiwix) || exit 1
    [ -n "$_kv" ] && { _ka=$(addr_of "$_kv") || exit 1; KIWIX_URL=http://$_ka:8080; }
    _wv=$(find_existing sausagewiki) || exit 1
    [ -n "$_wv" ] && { _wa=$(addr_of "$_wv") || exit 1; WIKI_URL=http://$_wa:8080; }
    if [ "$opt_provider" = local ]; then
        if [ "${RUSTMAD_LLM_ENGINE:-ollama}" = llamacpp ]; then
            # llama.cpp: embeddings on 8081, chat on 8080 (two servers, one model each).
            PROVIDER_URL=http://${ADDR_llm:?}:8081
            CHAT_PROVIDER_URL=http://$ADDR_llm:8080
            # The core sees the model folders (read only) for "waiting for a model".
            MODELS_DIR=/var/db/rustmad/models
        else
            PROVIDER_URL=http://${ADDR_llm:?}:11434
        fi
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
    if [ -n "${MODELS_DIR:-}" ]; then
        _lv=$(find_existing llm) || exit 1
        share_models "$_lv" "$ENV_NAME"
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
        # The routing graph build stops at 90 % of the jail memory limit (Sylve), not at the
        # host's memory: over it only the build child dies, with a reason.
        # Sylve without SYLVE_MEMORY gives the jail its default 2 GiB (lib/backend/sylve.sh).
        _jm=${SYLVE_MEMORY:-}
        [ -z "$_jm" ] && [ "${BACKEND:-}" = sylve ] && _jm=2147483648
        if [ -n "$_jm" ]; then
            echo "graph_memory_gb = $(awk -v b="$_jm" 'BEGIN { printf "%.1f", b * 0.9 / 1073741824 }')"
        fi
        echo
        echo '[mqtt]'
        echo "host = $(_toml_q "$MQTT_HOST")"
        echo "port = ${MQTT_PORT:-1883}"
        echo 'user = "rustmad"'
        echo "password = $(_toml_q "$MQTT_PASSWORD")"
    } > "$_mt"
    _fv=$(find_existing fetch) || exit 1
    [ -n "$_fv" ] || die 1 "maps: install the download queue (fetch) first"
    _uid=$(_rustmad_uid "$_fv")
    provision rustmad-maps MAPS_TOML="$_mt" RUSTMAD_UID="$_uid"
    rm -f "$_mt"
    share_rw "$ENV_NAME" "$_fv" maps /var/db/rustmad-maps/pbf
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

# install_mesh — the mesh BBS jail: mesh.toml (node address; the core over https as
# rustmad.home, trusting the proxy certificate), a core token for /mesh/* in both jails and
# [mesh] in the core config, the core registry entry, start. MQTT is optional here.
install_mesh() {
    _cv=$(find_existing core) || exit 1
    [ -n "$_cv" ] || die 1 "mesh: install the core first"
    if [ -n "${opt_mqtt_host:-$(_toml_sec_get "$CONF" mqtt host)}" ]; then
        [ -n "${MQTT_HOST:-}" ] && [ -n "${MQTT_PASSWORD:-}" ] || mqtt_setup
    fi
    _ma=$(addr_of "$ENV_NAME") || exit 1
    _ca=$(addr_of "$_cv") || exit 1
    _mt=$(mktemp) || die 1 "mesh: mktemp"
    chmod 600 "$_mt"
    {
        echo "# rustmad-mesh — written by installer/install.sh."
        echo 'listen = "0.0.0.0:8098"'
        echo "base_url = \"http://$_ma:8098\""
        echo 'token_file = "/usr/local/etc/rustmad/mesh.token"'
        echo 'state_dir = "/var/db/rustmad-mesh"'
        echo
        echo '[core]'
        echo 'url = "https://rustmad.home"'
        echo 'token_file = "/usr/local/etc/rustmad/mesh-core.token"'
        echo 'ca_file = "/usr/local/etc/rustmad/home.crt"'
        echo
        echo '[node]'
        echo 'transport = "http"'
        echo "http_url = $(_toml_q "$MESH_NODE_URL")"
        if [ -n "${MQTT_HOST:-}" ]; then
            echo
            echo '[mqtt]'
            echo "host = $(_toml_q "$MQTT_HOST")"
            echo "port = ${MQTT_PORT:-1883}"
            echo 'user = "rustmad"'
            echo "password = $(_toml_q "$MQTT_PASSWORD")"
        fi
    } > "$_mt"
    provision rustmad-mesh MESH_TOML="$_mt"
    rm -f "$_mt"
    CORE_JAIL=$(backend_jail "$_cv") || exit 1
    COMPONENT_JAIL=$(backend_jail "$ENV_NAME") || exit 1
    # The core answers /mesh/* only with this token; it goes through stdin, never argv.
    _tok=$(openssl rand -hex 32)
    printf '%s' "$_tok" | grep -Eqx '[0-9a-f]{64}' || die 1 "mesh: token not created (openssl rand)"
    printf '%s\n' "$_tok" | _cput "$CORE_JAIL" /usr/local/etc/rustmad/mesh-core.token 640 root:rustmad ||
        die 1 "mesh: token not written into the core jail"
    printf '%s\n' "$_tok" | _cput "$COMPONENT_JAIL" /usr/local/etc/rustmad/mesh-core.token 600 rustmad ||
        die 1 "mesh: token not written into the mesh jail"
    _tok=""
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    _cjx "$CORE_JAIL" sh -c 'grep -q "^\[mesh\]" "$1" || printf "\n[mesh]\n%s\n" "$2" >> "$1"' _ \
        "$LIVE_CONF" 'token_file = "/usr/local/etc/rustmad/mesh-core.token"' ||
        die 1 "mesh: [mesh] not added to the core config"
    # The proxy certificate (public) and the proxy name: the BBS calls https://rustmad.home.
    _cjx "$CORE_JAIL" cat /usr/local/etc/nginx/tls/home.crt |
        _cput "$COMPONENT_JAIL" /usr/local/etc/rustmad/home.crt 644 || die 1 "mesh: proxy certificate not copied"
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    _cjx "$COMPONENT_JAIL" sh -c 'grep -q "[[:space:]]rustmad\.home\$" /etc/hosts || echo "$1 rustmad.home" >> /etc/hosts' _ "$_ca" ||
        die 1 "mesh: /etc/hosts not written"
    # shellcheck disable=SC2034 # component_register (lib/components.sh) reads them
    COMPONENT_TOKEN_FILE=/usr/local/etc/rustmad/mesh.token
    # shellcheck disable=SC2034
    COMPONENT_TOKEN_OWNER=rustmad
    component_register mesh "http://$_ma:8098"
    _cjx "$COMPONENT_JAIL" service rustmad_mesh start || die 1 "mesh: the service did not start"
    _cjx "$CORE_JAIL" service rustmad restart || log "restart rustmad by hand: service rustmad restart"
    log "mesh: open Mesh BBS in rustmad, check the node link, add your nodes, turn the BBS on."
}

# install_sync — the node sync jail (rustmad-sync): sync.toml (tokens by file), the template
# (the uid of the jails it writes into), the shares of the core library (and the maps and
# model folders when they exist) under /var/db/rustmad-sync/kinds, the core's sync-ops token
# (stdin only, both jails), the peer file (--sync-peer-file), the proxy default server with
# the sync routes, the core registry entry, start, core restart.
install_sync() {
    _cv=$(find_existing core) || exit 1
    [ -n "$_cv" ] || die 1 "sync: install the core first"
    _name=${SYNC_NODE_NAME:-$(hostname -s 2>/dev/null || hostname)}
    printf '%s' "$_name" | grep -Eqx '[A-Za-z0-9._-]{1,64}' || die 2 "sync: bad node name [$_name] (SYNC_NODE_NAME)"
    if [ -n "$opt_sync_peer_file" ]; then
        [ -f "$opt_sync_peer_file" ] || die 2 "sync: no peer file $opt_sync_peer_file"
    fi
    if [ -n "${opt_mqtt_host:-$(_toml_sec_get "$CONF" mqtt host)}" ]; then
        [ -n "${MQTT_HOST:-}" ] && [ -n "${MQTT_PASSWORD:-}" ] || mqtt_setup
    fi
    _sa=$(addr_of "$ENV_NAME") || exit 1
    _ca=$(addr_of "$_cv") || exit 1
    _wv=$(find_existing sausagewiki) || exit 1
    _mv=$(find_existing maps) || exit 1
    _lv=$(find_existing llm) || exit 1
    _fv=$(find_existing fetch) || exit 1
    K=/var/db/rustmad-sync/kinds
    _st=$(mktemp) || die 1 "sync: mktemp"
    chmod 600 "$_st"
    {
        echo "# rustmad-sync — written by installer/install.sh."
        echo 'listen = "0.0.0.0:8098"'
        echo "base_url = \"http://$_sa:8098\""
        echo "node_name = $(_toml_q "$_name")"
        echo 'token_file = "/usr/local/etc/rustmad/sync.token"'
        echo 'data_dir = "/var/db/rustmad-sync"'
        echo 'peer_file = "/var/db/rustmad-sync/peer.json"'
        # The core listens on 127.0.0.1: its sync API through the proxy gate (default-https.conf.in).
        echo "core_url = \"http://$_ca:8091\""
        echo 'core_token_file = "/usr/local/etc/rustmad/sync-core.token"'
        [ -n "$_wv" ] && echo "wiki_url = \"http://$(addr_of "$_wv"):8080\""
        if [ -n "$_mv" ]; then
            echo "maps_url = \"http://$(addr_of "$_mv"):8096\""
            echo 'maps_token_file = "/usr/local/etc/rustmad/sync-maps.token"'
        fi
        printf '\n[[kinds]]\nkind = "books"\ndir = "%s/library"\n' "$K"
        printf '\n[[kinds]]\nkind = "uploads"\ndir = "%s/library"\n' "$K"
        [ -n "$_mv" ] && printf '\n[[kinds]]\nkind = "maps"\ndir = "%s/rustmad-maps"\n' "$K"
        [ -n "$_lv" ] && printf '\n[[kinds]]\nkind = "models"\ndir = "%s/models"\n' "$K"
        if [ -n "${MQTT_HOST:-}" ]; then
            echo
            echo '[mqtt]'
            echo "host = $(_toml_q "$MQTT_HOST")"
            echo "port = ${MQTT_PORT:-1883}"
            echo 'user = "rustmad"'
            echo "password = $(_toml_q "$MQTT_PASSWORD")"
        fi
    } > "$_st"
    # Received files must belong to the jails that use them: the queue/maps uid, else the core's.
    if [ -n "$_fv" ]; then _uid=$(_rustmad_uid "$_fv"); else _uid=$(_rustmad_uid "$_cv"); fi
    provision rustmad-sync SYNC_TOML="$_st" RUSTMAD_UID="$_uid"
    rm -f "$_st"
    CORE_JAIL=$(backend_jail "$_cv") || exit 1
    COMPONENT_JAIL=$(backend_jail "$ENV_NAME") || exit 1
    _share_mount "$_cv" "$ENV_NAME" /var/db/rustmad/library "$K" library
    [ -n "$_mv" ] && _share_mount "$_mv" "$ENV_NAME" /var/db/rustmad-maps "$K" maps
    [ -n "$_lv" ] && _share_mount "$_lv" "$ENV_NAME" /var/db/rustmad-llm/models "$K" models
    log "sync: the core library$([ -n "$_mv" ] && echo ", maps")$([ -n "$_lv" ] && echo ", models") shared with the sync jail (nullfs rw)"
    # /ops/sync/* of the core opens with this token only; it goes through stdin, never argv.
    _tok=$(openssl rand -hex 32)
    printf '%s' "$_tok" | grep -Eqx '[0-9a-f]{64}' || die 1 "sync: token not created (openssl rand)"
    printf '%s\n' "$_tok" | _cput "$CORE_JAIL" /usr/local/etc/rustmad/sync-ops.token 640 root:rustmad ||
        die 1 "sync: token not written into the core jail"
    printf '%s\n' "$_tok" | _cput "$COMPONENT_JAIL" /usr/local/etc/rustmad/sync-core.token 600 rustmad ||
        die 1 "sync: token not written into the sync jail"
    _tok=""
    if [ -n "$_mv" ]; then
        # A maps token for sync only (maps opens /api/sync/* with it, nothing else).
        _mj=$(backend_jail "$_mv") || exit 1
        _tok=$(openssl rand -hex 32)
        printf '%s' "$_tok" | grep -Eqx '[0-9a-f]{64}' || die 1 "sync: maps token not created (openssl rand)"
        printf '%s\n' "$_tok" | _cput "$_mj" /usr/local/etc/rustmad/sync-maps.token 600 rustmad ||
            die 1 "sync: token not written into the maps jail"
        printf '%s\n' "$_tok" | _cput "$COMPONENT_JAIL" /usr/local/etc/rustmad/sync-maps.token 600 rustmad ||
            die 1 "sync: maps token not written into the sync jail"
        _tok=""
        # shellcheck disable=SC2016 # sh inside the jail expands the variables
        _cjx "$_mj" sh -c 'grep -q "^sync_token_file" "$1" || { t=$(mktemp "$1.XXXXXX") && { printf "%s\n" "$2"; cat "$1"; } > "$t" && chmod 640 "$t" && chown root:rustmad "$t" && mv -f "$t" "$1"; }' _ \
            /usr/local/etc/rustmad/maps.toml 'sync_token_file = "/usr/local/etc/rustmad/sync-maps.token"' ||
            die 1 "sync: sync_token_file not added to maps.toml"
        _cjx "$_mj" service rustmad_maps restart || log "restart maps by hand: service rustmad_maps restart"
    fi
    if [ -n "$opt_sync_peer_file" ]; then
        _cput "$COMPONENT_JAIL" /var/db/rustmad-sync/peer.json 600 rustmad < "$opt_sync_peer_file" ||
            die 1 "sync: the peer file not copied"
    fi
    SYNC_ADDR=$_sa sync_proxy_open
    # shellcheck disable=SC2034 # component_register (lib/components.sh) reads them
    COMPONENT_TOKEN_FILE=/usr/local/etc/rustmad/sync.token
    # shellcheck disable=SC2034
    COMPONENT_TOKEN_OWNER=rustmad
    component_register sync "http://$_sa:8098"
    _cjx "$COMPONENT_JAIL" service rustmad_sync start || die 1 "sync: the service did not start"
    _cjx "$CORE_JAIL" service rustmad restart || log "restart rustmad by hand: service rustmad restart"
    log "sync: open Sync in rustmad: pair with another node, then Sync now."
}

# sync_proxy_open — the proxy default https server gets the sync routes to $SYNC_ADDR:8098
# (other nodes come by IP); sync_proxy_close — back to the closed default server.
sync_proxy_open() {
    sed "s|@SYNC_ADDR@|$SYNC_ADDR|g" "$REPO/deploy/rustmad-sync/freebsd/default-https.conf.in" |
        _sync_proxy_put
}

sync_proxy_close() {
    _cv=$(find_existing core) || exit 1
    [ -n "$_cv" ] || return 0
    CORE_JAIL=$(backend_jail "$_cv") || exit 1
    _sync_proxy_put < "$REPO/deploy/proxy/freebsd/default-https.conf"
}

_sync_proxy_put() {
    _cput "$CORE_JAIL" /usr/local/etc/nginx/default-https.conf 644 || die 1 "sync: proxy config not written"
    _cjx "$CORE_JAIL" nginx -t || die 1 "sync: nginx -t failed"
    _cjx "$CORE_JAIL" service nginx reload || log "reload nginx by hand: service nginx reload"
}

# install_assistant — the ZeroClaw jail (OS image): the template, then the config with the core
# tokens (stdin only), the proxy name and certificate (it calls https://rustmad.home/mcp),
# zeroclaw_url in the core config; the core is restarted, ZeroClaw started.
install_assistant() {
    _cv=$(find_existing core) || exit 1
    [ -n "$_cv" ] || die 1 "assistant: install the core first"
    CORE_JAIL=$(backend_jail "$_cv") || exit 1
    _ca=$(addr_of "$_cv") || exit 1
    provision zeroclaw
    _zj=$(backend_jail "$ENV_NAME") || exit 1
    _za=$(addr_of "$ENV_NAME") || exit 1
    if [ -n "${ADDR_llm:-}" ] && [ "${RUSTMAD_LLM_ENGINE:-ollama}" = llamacpp ]; then
        set -- llamacpp "http://$ADDR_llm:8080" local
    elif [ -n "${ADDR_llm:-}" ]; then
        set -- ollama "http://$ADDR_llm:11434" "${PROVIDER_MODEL:-qwen3:8b}"
    else
        set -- ollama "${PROVIDER_URL:-$(_toml_sec_get "$CONF" provider base_url)}" "${PROVIDER_MODEL:-qwen3:8b}"
    fi
    # Tokens: shell variables, exported only to the awk of zeroclaw_config.
    _zat=$(_cjx "$CORE_JAIL" sed -n 's/^api_token = "\(.*\)"$/\1/p' "$LIVE_CONF")
    _zot=$(_cjx "$CORE_JAIL" sed -n 's/^agent_ops_token = "\(.*\)"$/\1/p' "$LIVE_CONF")
    [ -n "$_zat" ] && [ -n "$_zot" ] || die 1 "assistant: core tokens not found in $LIVE_CONF"
    ZC_API_TOKEN=$_zat ZC_OPS_TOKEN=$_zot zeroclaw_config "$REPO/agent/zeroclaw.toml" "$@" |
        _cput "$_zj" /home/zeroclaw/.zeroclaw/config.toml 600 zeroclaw || die 1 "assistant: config not written"
    _zat=""
    _zot=""
    _cjx "$CORE_JAIL" cat /usr/local/etc/nginx/tls/home.crt |
        _cput "$_zj" /usr/local/etc/rustmad/home.crt 644 || die 1 "assistant: proxy certificate not copied"
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    _cjx "$_zj" sh -c 'grep -q "[[:space:]]rustmad\.home\$" /etc/hosts || echo "$1 rustmad.home" >> /etc/hosts' _ "$_ca" ||
        die 1 "assistant: /etc/hosts not written"
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    # The config holds tokens: the temp copy is private (umask 077, mktemp); writing back
    # through `cat >` keeps the owner and mode of the original.
    _cjx "$CORE_JAIL" sh -c 'grep -q "^zeroclaw_url = " "$1" && exit 0; umask 077; t=$(mktemp "$1.XXXXXX") || exit 1; if printf "%s\n" "$2" > "$t" && cat "$1" >> "$t" && cat "$t" > "$1"; then rm -f "$t"; exit 0; fi; rm -f "$t"; exit 1' _ \
        "$LIVE_CONF" "zeroclaw_url = \"http://$_za:42617\"" || die 1 "assistant: zeroclaw_url not added to the core config"
    # The gateway has no pairing: pf lets only the core's interface reach it (the image's
    # pf.conf blocks the port for everyone else). The source address is not trusted.
    _zif=$(backend_ifname "$_cv") || exit 1
    _anchor=${RUSTMAD_PF_ANCHOR:-/usr/local/etc/rustmad/pf.anchor}
    # Pass and block name the same address: the block in pf.conf covers only 10.77.0.11.
    printf 'pass in quick on %s inet proto tcp to %s port 42617\nblock in quick inet proto tcp to %s port 42617\n' \
        "$_zif" "$_za" "$_za" |
        as_root tee "$_anchor" >/dev/null || die 1 "assistant: pf anchor not written"
    as_root pfctl -a rustmad -f "$_anchor" || die 1 "assistant: pf anchor not loaded (pfctl -a rustmad -f $_anchor)"
    _cjx "$CORE_JAIL" service rustmad restart || log "restart rustmad by hand: service rustmad restart"
    _cjx "$_zj" service zeroclaw start || die 1 "assistant: the service did not start"
    log "assistant: ready (ZeroClaw at http://$_za:42617)."
}

# The uid of `rustmad` in new jails that share files (fetch and the components).
RUSTMAD_UID_DEFAULT=8090

# _rustmad_uid <env> — uid of the rustmad user in the environment; the default if none.
_rustmad_uid() {
    _u=$(_cjx "$(backend_jail "$1")" id -u rustmad 2>/dev/null) || _u=""
    case $_u in '' | *[!0-9]*) echo "$RUSTMAD_UID_DEFAULT" ;; *) echo "$_u" ;; esac
}

# share_core_library <core env> <fetch gid> — ZIM downloads of the core (Library tab, "Add
# books"): fetch writes into the core library. The core and fetch users may have different
# uids, so the library folder gets a group with the fetch gid (the core user is a member),
# mode 2770, then the rw share. The core service is stopped around it: nothing in its jail
# can swap the folder for a link between the check and the mount (it is restarted later).
share_core_library() {
    _scj=$(backend_jail "$1") || exit 1
    _cjx "$_scj" service rustmad stop >/dev/null 2>&1 || true
    # shellcheck disable=SC2016 # sh inside the jail expands $1
    _cjx "$_scj" sh -c 'test -d "$1" && ! test -L "$1"' _ /var/db/rustmad/library ||
        die 1 "fetch: /var/db/rustmad/library in the core jail is not a plain folder"
    if ! _cjx "$_scj" pw groupshow rustmad-dl >/dev/null 2>&1; then
        _cjx "$_scj" pw groupadd rustmad-dl -g "$2" ||
            die 1 "fetch: group rustmad-dl (gid $2) in the core jail was not created"
    fi
    _cjx "$_scj" pw groupmod rustmad-dl -m rustmad ||
        die 1 "fetch: the core user did not join group rustmad-dl"
    if ! _cjx "$_scj" chgrp -h rustmad-dl /var/db/rustmad/library ||
        ! _cjx "$_scj" chmod -h 2770 /var/db/rustmad/library; then
        die 1 "fetch: the core library folder did not get group rustmad-dl"
    fi
    share_rw "$1" "$ENV_NAME" core /var/db/rustmad/library
}

# install_fetch — the download queue jail: fetch.toml (MQTT, token file, requesters), the
# template with the shared uid, the core registry entry, start. An existing maps jail keeps
# its uid (fetch takes it) and gets its share.
install_fetch() {
    [ -n "${MQTT_HOST:-}" ] && [ -n "${MQTT_PASSWORD:-}" ] || mqtt_setup
    [ -n "${MQTT_HOST:-}" ] || die 2 "fetch needs an MQTT broker: give --mqtt-host"
    _cv=$(find_existing core) || exit 1
    [ -n "$_cv" ] || die 1 "fetch: install the core first"
    _fa=$(addr_of "$ENV_NAME") || exit 1
    _mv=$(find_existing maps) || exit 1
    _uid=$RUSTMAD_UID_DEFAULT
    [ -n "$_mv" ] && _uid=$(_rustmad_uid "$_mv")
    _ft=$(mktemp) || die 1 "fetch: mktemp"
    chmod 600 "$_ft"
    {
        echo "# rustmad-fetch — written by installer/install.sh."
        echo 'listen = "0.0.0.0:8097"'
        echo "base_url = \"http://$_fa:8097\""
        echo 'token_file = "/usr/local/etc/rustmad/fetch.token"'
        echo 'root = "/var/db/rustmad-fetch/data"'
        echo 'state_dir = "/var/db/rustmad-fetch/state"'
        echo 'curl = "/usr/local/bin/curl"'
        echo 'requesters = ["maps", "core"]'
        echo
        echo '[mqtt]'
        echo "host = $(_toml_q "$MQTT_HOST")"
        echo "port = ${MQTT_PORT:-1883}"
        echo 'user = "rustmad"'
        echo "password = $(_toml_q "$MQTT_PASSWORD")"
    } > "$_ft"
    provision rustmad-fetch FETCH_TOML="$_ft" RUSTMAD_UID="$_uid"
    rm -f "$_ft"
    if [ -n "$_mv" ]; then
        # The maps service writes in /var/db/rustmad-maps: stop it, so nothing in its jail
        # can swap the download folder for a link between the check and the mount.
        _mj=$(backend_jail "$_mv") || exit 1
        _cjx "$_mj" service rustmad_maps stop >/dev/null 2>&1 || true
        # Made by the rustmad user itself: no root chown that could follow a link.
        as_root jexec -U rustmad "$_mj" mkdir -p -m 750 /var/db/rustmad-maps/pbf ||
            die 1 "fetch: the download folder in the maps jail was not created"
        # shellcheck disable=SC2016 # sh inside the jail expands $1
        _cjx "$_mj" sh -c 'test -d "$1" && ! test -L "$1"' _ /var/db/rustmad-maps/pbf ||
            die 1 "fetch: /var/db/rustmad-maps/pbf in the maps jail is not a plain folder"
        share_rw "$_mv" "$ENV_NAME" maps /var/db/rustmad-maps/pbf
        _cjx "$_mj" service rustmad_maps start || log "maps: start it by hand: service rustmad_maps start"
    fi
    share_core_library "$_cv" "$_uid"
    CORE_JAIL=$(backend_jail "$_cv") || exit 1
    COMPONENT_JAIL=$(backend_jail "$ENV_NAME") || exit 1
    # shellcheck disable=SC2034 # component_register (lib/components.sh) reads them
    COMPONENT_TOKEN_FILE=/usr/local/etc/rustmad/fetch.token
    # shellcheck disable=SC2034
    COMPONENT_TOKEN_OWNER=rustmad
    component_register fetch "http://$_fa:8097"
    _cjx "$COMPONENT_JAIL" service rustmad_fetch start || die 1 "fetch: the service did not start"
    _cjx "$CORE_JAIL" service rustmad restart || log "restart rustmad by hand: service rustmad restart"
    log "fetch: the download queue is ready (Downloads in the rustmad menu)."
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
