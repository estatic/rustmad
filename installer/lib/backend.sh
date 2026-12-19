# Selecting and loading the deployment backend.
#
# Driver contract installer/lib/backend/<name>.sh. The argument is the environment name (env_name):
#   backend_detect                 0 — the backend is available on the host
#   backend_create <env>           environment: storage, network (DHCP), autostart
#   backend_start <env> / backend_stop <env>
#   backend_status <env>           running | stopped | absent
#   backend_addr <env>             IP of the environment
#   backend_destroy <env>          remove the environment and its data (own only: backend_guard)
#   backend_list                   names of the rustmad environments in the backend
#   backend_exec <env> <cmd...>    a command inside the environment
#   backend_root <env>             the environment root on the host
#   backend_jail <env>             the jail name in the kernel (for jexec and the provision.sh templates)
#   backend_ifname <env>           the host-side interface of the environment (pf rules; jail, mock)

BACKENDS="sylve jail mock"

# env_name <svc> — environment name of a service: rustmad-<svc> (prefix — RUSTMAD_NAME_PREFIX).
env_name() { printf '%s%s\n' "${RUSTMAD_NAME_PREFIX:-rustmad-}" "$1"; }

# backend_default — the default backend: Sylve installed and running → sylve, else jail.
backend_default() {
    if pkg info -e sylve >/dev/null 2>&1 && service sylve status >/dev/null 2>&1; then
        echo sylve
    else
        echo jail
    fi
}

# backend_select [name] — sets BACKEND and loads the driver. Empty — backend_default.
backend_select() {
    _b=${1:-}
    [ -n "$_b" ] || _b=$(backend_default)
    case " $BACKENDS " in
        *" $_b "*) ;;
        *) die 2 "unknown backend: $_b (available: sylve, jail, mock)" ;;
    esac
    BACKEND=$_b
    export BACKEND
    # shellcheck disable=SC1090
    . "$INSTALLER_LIB/backend/$_b.sh"
}

_created_file() { printf '%s/created\n' "${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}"; }

# backend_record <env> — remember: the installer created this environment.
backend_record() {
    _f=$(_created_file)
    as_root mkdir -p "$(dirname "$_f")"
    grep -qxF "$1" "$_f" 2>/dev/null || printf '%s\n' "$1" | as_root tee -a "$_f" >/dev/null
}

_pending_file() { printf '%s/pending\n' "${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}"; }

# backend_pending <env> — the environment is being set up; backend_ready <env> — it is set up.
# An environment still pending at the next run is half-made (a template failed, the power went off).
backend_pending() {
    _f=$(_pending_file)
    as_root mkdir -p "$(dirname "$_f")"
    grep -qxF "$1" "$_f" 2>/dev/null || printf '%s\n' "$1" | as_root tee -a "$_f" >/dev/null
}
backend_ready() {
    _f=$(_pending_file)
    [ -f "$_f" ] || return 0
    # shellcheck disable=SC2016 # the inner sh expands $1 and $2
    as_root sh -c 'grep -vxF "$1" "$2" > "$2.new"; mv "$2.new" "$2"' _ "$1" "$_f"
}
backend_is_pending() { grep -qxF "$1" "$(_pending_file)" 2>/dev/null; }

# backend_forget <env> — drop the record after removal.
backend_forget() {
    backend_ready "$1"
    _f=$(_created_file)
    [ -f "$_f" ] || return 0
    # The journal belongs to root (as_root): replace it whole under as_root.
    # shellcheck disable=SC2016 # the inner sh expands $1 and $2
    as_root sh -c 'grep -vxF "$1" "$2" > "$2.new"; mv "$2.new" "$2"' _ "$1" "$_f"
}

# backend_guard <env> — only our own may be removed: the name rustmad-* and a journal record.
# Otherwise — exit with code 3. Existing user jails are never removed.
backend_guard() {
    case "$1" in
        rustmad-*) ;;
        *) die 3 "refused: environment $1 was not created by the rustmad installer" ;;
    esac
    grep -qxF "$1" "$(_created_file)" 2>/dev/null ||
        die 3 "refused: environment $1 is not in the installer journal ($(_created_file))"
}
