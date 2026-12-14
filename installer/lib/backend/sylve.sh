# sylve driver: the jail life cycle through the Sylve HTTP API,
# commands inside through jexec. Secrets never reach argv: the request body is a file,
# the Authorization header goes through curl's stdin (-H @-). The token is in a private folder (700).

SYLVE_URL=${SYLVE_URL:-https://127.0.0.1:8181/api}
SYLVE_POOL=${SYLVE_POOL:-zroot}
SYLVE_SWITCH=${SYLVE_SWITCH:-aaa}
_SYLVE_DIR=$(mktemp -d "${TMPDIR:-/tmp}/rustmad-sylve.XXXXXX") || die 1 "Sylve: could not create a temporary folder"
chmod 700 "$_SYLVE_DIR"
# Limit of one Sylve request: a hung API does not hold the installer.
SYLVE_TIMEOUT=${SYLVE_TIMEOUT:-60}

# sylve_logout — forget the token. sylve_cleanup — remove the private folder (in the installer trap).
sylve_logout() { rm -f "$_SYLVE_DIR/token"; }
sylve_cleanup() { rm -rf "$_SYLVE_DIR"; }

_json_esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

# JSON array objects — one per line (Sylve answers have no nested arrays in elements).
_objects() { awk 'BEGIN { RS = "\001" } { gsub(/\},[ \t\r\n]*\{/, "}\n{"); print }'; }

_sylve_login() {
    _pf=${RUSTMAD_SYLVE_PASS_FILE:-$HOME/.config/rustmad/sylve.pass}
    [ -r "$_pf" ] || die 1 "Sylve: no password file $_pf (RUSTMAD_SYLVE_PASS_FILE)"
    (
        umask 077
        printf '{"username":"%s","password":"%s","authType":"%s","remember":false}' \
            "$(_json_esc "${SYLVE_USER:-rustmad}")" "$(_json_esc "$(cat "$_pf")")" \
            "${SYLVE_AUTH_TYPE:-sylve}" > "$_SYLVE_DIR/login.json"
    )
    _code=$(curl -sk --max-time "$SYLVE_TIMEOUT" -o "$_SYLVE_DIR/out" -w '%{http_code}' -H 'Content-Type: application/json' \
        --data @"$_SYLVE_DIR/login.json" "$SYLVE_URL/auth/login")
    rm -f "$_SYLVE_DIR/login.json"
    [ "$_code" = 200 ] || die 1 "Sylve: login failed (HTTP $_code)"
    (umask 077; json_get token < "$_SYLVE_DIR/out" > "$_SYLVE_DIR/token") ||
        die 1 "Sylve: no token in the login answer"
}

# _sylve <method> <path> [JSON body] — a request; the answer is in $_SYLVE_DIR/out.
# 401 — one repeated login. 409 lifecycle_task_in_progress (Sylve is still finishing
# a start or a stop) — wait and retry, up to RUSTMAD_WAIT_SECS tries.
# Not 2xx — error. A 2xx answer that is not JSON (Sylve serves the UI page for an unknown API path —
# as with the old /jail/action/…, /jail/state/… in Sylve 0.3.1) — error.
# Do not call inside $(...): the answer is a file, and die is lost in a subshell.
_sylve() {
    _sylve_raw "$@"
    _sylve_check "$1" "$2"
}

# _sylve_check <method> <path> — the result of _sylve_raw: 2xx with JSON — success, else die.
_sylve_check() {
    case $_code in
        2??)
            case "$(tr -d ' \t\r\n' < "$_SYLVE_DIR/out" | head -c 1)" in
                '{' | '[') return 0 ;;
            esac
            die 1 "Sylve: $1 $2 — the answer is not JSON (is this API path missing in this Sylve version?)"
            ;;
        401) die 1 "Sylve: access denied after a repeated login ($1 $2)" ;;
        *) die 1 "Sylve: $1 $2 — HTTP $_code: $(head -c 300 "$_SYLVE_DIR/out")" ;;
    esac
}

# _sylve_raw — a request without checking the result: the code in $_code, the answer in $_SYLVE_DIR/out.
_sylve_raw() {
    [ -s "$_SYLVE_DIR/token" ] || _sylve_login
    if [ -n "${3:-}" ]; then (umask 077; printf '%s' "$3" > "$_SYLVE_DIR/body.json"); fi
    _relogin=0
    _busy=0
    while :; do
        if [ -n "${3:-}" ]; then
            _code=$(printf 'Authorization: Bearer %s\n' "$(cat "$_SYLVE_DIR/token")" |
                curl -sk --max-time "$SYLVE_TIMEOUT" -o "$_SYLVE_DIR/out" -w '%{http_code}' -X "$1" -H @- \
                    -H 'Content-Type: application/json' --data @"$_SYLVE_DIR/body.json" "$SYLVE_URL$2")
        else
            _code=$(printf 'Authorization: Bearer %s\n' "$(cat "$_SYLVE_DIR/token")" |
                curl -sk --max-time "$SYLVE_TIMEOUT" -o "$_SYLVE_DIR/out" -w '%{http_code}' -X "$1" -H @- "$SYLVE_URL$2")
        fi
        if [ "$_code" = 401 ] && [ "$_relogin" = 0 ]; then
            _relogin=1
            _sylve_login
            continue
        fi
        if [ "$_code" = 409 ] && grep -q lifecycle_task_in_progress "$_SYLVE_DIR/out"; then
            _busy=$((_busy + 1))
            if [ "$_busy" -lt "${RUSTMAD_WAIT_SECS:-60}" ]; then
                sleep "${RUSTMAD_POLL_SECS:-1}"
                continue
            fi
        fi
        break
    done
    rm -f "$_SYLVE_DIR/body.json"
}

# _jail_find <env> — the jail object from /jail/simple in _OBJ (empty — no such jail).
# The result is a variable, not output: an API error (die) is not lost in $(...).
_jail_find() {
    _sylve GET /jail/simple
    _OBJ=$(_objects < "$_SYLVE_DIR/out" | grep -F "\"name\":\"$1\"" | head -1)
}

# _ctid <env> — the jail CTID in _CT; no jail — error.
_ctid() {
    _jail_find "$1"
    [ -n "$_OBJ" ] || die 1 "Sylve: no jail $1"
    _CT=$(printf '%s' "$_OBJ" | json_get ctId)
}

# _kname <ctid> — the jail name in the kernel (by the root path).
_kname() {
    jls -h name path 2>/dev/null | awk -v p="/$SYLVE_POOL/sylve/jails/$1" '$2 == p { print $1; exit }'
}

# _wait_state <ctid> <ACTIVE|INACTIVE>
_wait_state() {
    _n=0
    _limit=${RUSTMAD_WAIT_SECS:-60}
    while :; do
        _sylve GET "/jail/$1/state"
        [ "$(json_get state < "$_SYLVE_DIR/out")" = "$2" ] && return 0
        _n=$((_n + 1))
        [ "$_n" -lt "$_limit" ] || die 1 "Sylve: jail $1 did not reach $2 in $_limit tries"
        sleep "${RUSTMAD_POLL_SECS:-1}"
    done
}

backend_detect() {
    _c=$(curl -sk --max-time "$SYLVE_TIMEOUT" -o /dev/null -w '%{http_code}' "$SYLVE_URL/auth/login" 2>/dev/null)
    [ -n "$_c" ] && [ "$_c" != 000 ]
}

backend_create() {
    _jail_find "$1"
    [ -z "$_OBJ" ] || die 1 "Sylve: jail $1 already exists"
    _ver=$(freebsd-version -u | sed 's/-p[0-9]*$//')
    _sylve GET /utilities/downloads
    _base=$(_objects < "$_SYLVE_DIR/out" | grep -F '"uType":"base-rootfs"' |
        grep -F "/$_ver/base.txz" | head -1 | json_get uuid) ||
        die 1 "Sylve: no FreeBSD base $_ver (base.txz). Download it in Sylve: Utilities → Downloads."
    _sylve GET /jail/simple
    _max=$(grep -o '"ctId":[0-9]*' "$_SYLVE_DIR/out" | cut -d: -f2 | sort -n | tail -1)
    _ct=$((${_max:-99} + 1))
    # Into the journal before creation: a failure in the middle (POST timeout with the jail created)
    # must not leave an environment that remove refuses to delete.
    backend_record "$1"
    # Limits: SYLVE_LIMITS=false lifts them (the core build and the llm model do not fit into 2 GiB).
    # Leftovers of a removed jail with the same CTID (dataset still busy) — Sylve 409
    # jail_create_stale_artifacts_detected: the next CTID, up to 10 tries.
    _try=0
    while :; do
        _body=$(printf '{"name":"%s","ctId":%s,"pool":"%s","type":"freebsd","base":"%s","switchName":"%s","dhcp":true,"slaac":false,"inheritIPv4":false,"inheritIPv6":false,"resourceLimits":%s,"cores":%s,"memory":%s,"startAtBoot":true,"startOrder":0,"cleanEnvironment":true,"allowedOptions":["allow.set_hostname","allow.raw_sockets","allow.socket_af","allow.reserved_ports","allow.mount.devfs"],"hooks":{"start":{"enabled":true,"script":"/bin/sh /etc/rc"},"stop":{"enabled":true,"script":"/bin/sh /etc/rc.shutdown"}}}' \
        "$1" "$_ct" "$SYLVE_POOL" "$_base" "$SYLVE_SWITCH" "${SYLVE_LIMITS:-true}" "${SYLVE_CORES:-2}" "${SYLVE_MEMORY:-2147483648}")
        _sylve_raw POST /jail "$_body"
        if [ "$_code" = 409 ] && grep -q jail_create_stale_artifacts_detected "$_SYLVE_DIR/out" &&
            [ "$_try" -lt 9 ]; then
            log "Sylve: CTID $_ct is taken by leftovers of a removed jail — taking $((_ct + 1))"
            _try=$((_try + 1))
            _ct=$((_ct + 1))
            continue
        fi
        _sylve_check POST /jail
        break
    done
}

backend_start() {
    _ctid "$1"
    _sylve POST "/jail/$_CT/actions/start"
    _wait_state "$_CT" ACTIVE
}

backend_stop() {
    _ctid "$1"
    _sylve POST "/jail/$_CT/actions/stop"
    _wait_state "$_CT" INACTIVE
}

backend_status() {
    _jail_find "$1"
    if [ -z "$_OBJ" ]; then
        echo absent
    elif [ "$(printf '%s' "$_OBJ" | json_get state)" = ACTIVE ]; then
        echo running
    else
        echo stopped
    fi
}

# backend_addr <env> — IPv4 on the vnet interface (<name>_net<N>b) after DHCP.
backend_addr() {
    _ctid "$1"
    _k=$(_kname "$_CT")
    [ -n "$_k" ] || die 1 "Sylve: jail $1 is not running"
    _n=0
    _limit=${RUSTMAD_WAIT_SECS:-120}
    while :; do
        _ip=$(as_root jexec "$_k" ifconfig 2>/dev/null |
            awk '/^[^ \t]/ { ifn = $1 } /^[ \t]+inet / && ifn ~ /_net[0-9]+b:$/ { print $2; exit }')
        [ -n "$_ip" ] && { echo "$_ip"; return 0; }
        _n=$((_n + 1))
        [ "$_n" -lt "$_limit" ] || die 1 "service $1: no DHCP address in $_limit s"
        sleep 1
    done
}

backend_destroy() {
    backend_guard "$1"
    _jail_find "$1"
    [ -n "$_OBJ" ] || { backend_forget "$1"; return 0; }
    _ct=$(printf '%s' "$_OBJ" | json_get ctId)
    if [ "$(printf '%s' "$_OBJ" | json_get state)" = ACTIVE ]; then
        _sylve POST "/jail/$_ct/actions/stop"
        _wait_state "$_ct" INACTIVE
    fi
    _sylve DELETE "/jail/$_ct?deletemacs=true&deleterootfs=true"
    # Sylve leaves the host side of the epair on the bridge. Remove it by the description
    # "(<name>) (<ctid>)": that is how Sylve labels jail interfaces — foreign ones are not touched.
    for _if in $(ifconfig -l 2>/dev/null); do
        case "$(ifconfig "$_if" 2>/dev/null)" in
            *"description: ($1) ($_ct)"*) as_root ifconfig "$_if" destroy >/dev/null 2>&1 || true ;;
        esac
    done
    backend_forget "$1"
}

backend_list() {
    _sylve GET /jail/simple
    _objects < "$_SYLVE_DIR/out" | sed -n 's/.*"name":"\(rustmad-[^"]*\)".*/\1/p'
}

backend_exec() {
    _e=$1
    shift
    _ctid "$_e"
    _k=$(_kname "$_CT")
    [ -n "$_k" ] || die 1 "Sylve: jail $_e is not running"
    as_root jexec "$_k" "$@"
}

backend_root() {
    _ctid "$1"
    echo "/$SYLVE_POOL/sylve/jails/$_CT"
}

# backend_jail <env> — the jail name in the kernel (Sylve gives its own, for example aaaez).
# backend_ifname — not used with Sylve (the assistant jail is for the OS image only).
backend_ifname() { die 1 "sylve: no host interface name for $1"; }

backend_jail() {
    _ctid "$1"
    _k=$(_kname "$_CT")
    [ -n "$_k" ] || die 1 "Sylve: jail $1 is not running"
    echo "$_k"
}
