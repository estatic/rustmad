# Shared functions of the templates deploy/<svc>/freebsd/provision.sh.
# Environment: JAIL — the jail name in the kernel, REPO — the rustmad repository root,
# AS_ROOT — privilege elevation (default doas).
#
# Security: nothing is written or deleted in the jail root from the host.
# The build runs third-party code (crate build scripts) as builder; it can swap
# folders for links. So all file operations run inside the jail (jexec):
# links there resolve within the jail. Files from the host go through stdin (put).
# A template is idempotent: a re-run brings the service to a working state.
set -eu
: "${JAIL:?JAIL — the jail name in the kernel}" "${REPO:?REPO — the repository root}"
AS_ROOT=${AS_ROOT-doas}

# need <VARIABLE> <purpose> — a required template variable.
need() {
    eval "_v=\${$1:-}"
    [ -n "$_v" ] || { echo "provision: variable $1 is required ($2)" >&2; exit 2; }
}

# in_jail <command…> — runs in the jail. Right after the first packages go into a fresh
# Sylve jail, the host may not find the jail by name for a while (seen with pkg 2.9):
# wait up to 2 minutes until jls sees it.
in_jail() {
    _w=0
    until $AS_ROOT jls -j "$JAIL" jid >/dev/null 2>&1 || [ "$_w" -ge 60 ]; do
        _w=$((_w + 1))
        sleep 2
    done
    $AS_ROOT jexec "$JAIL" "$@"
}
as_user() {
    _u=$1
    shift
    $AS_ROOT jexec -U "$_u" "$JAIL" "$@"
}
# Package scripts may fail under `pkg -j` right after the jail starts (pkg 2.9 on the
# host): refresh the library cache anyway, or programs linked to new libraries do not
# start; the packages count when they are installed.
pkg_add() {
    _pr=0
    $AS_ROOT pkg -j "$JAIL" install -y "$@" || _pr=1
    in_jail service ldconfig restart >/dev/null
    [ "$_pr" = 0 ] && return 0
    for _p in "$@"; do
        $AS_ROOT pkg -j "$JAIL" info -e "$_p" || return 1
    done
}

# put <path in the jail> <mode> [owner[:group]] < file — a file from the host into the jail.
# The jail's root writes it inside the jail: a temporary file, mode, owner, then mv.
put() {
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    in_jail sh -c ': put; d=$1; mkdir -p "$(dirname "$d")" && cat > "$d.new" && chmod "$2" "$d.new" && { [ -z "$3" ] || chown "$3" "$d.new"; } && mv -f "$d.new" "$d"' _ "$1" "$2" "${3:-}"
}

# user_add <name> <home folder> <shell> [-m] — a user, if it does not exist.
user_add() {
    in_jail pw usershow "$1" >/dev/null 2>&1 || in_jail pw useradd "$1" -d "$2" -s "$3" ${4:+"$4"}
}

# user_add_uid <uid> <name> <home folder> <shell> — a user with a fixed uid, if it does not
# exist (jails that share files keep one uid for `rustmad`).
user_add_uid() {
    in_jail pw usershow "$2" >/dev/null 2>&1 || in_jail pw useradd "$2" -u "$1" -d "$3" -s "$4"
}

# svc_up <service> [rc.conf variables...] — enable and start; if running — restart.
svc_up() {
    _s=$1
    shift
    in_jail sysrc "${_s}_enable=YES" "$@" >/dev/null
    if in_jail service "$_s" status >/dev/null 2>&1; then
        in_jail service "$_s" restart
    else
        in_jail service "$_s" start
    fi
}

# cargo_build <folder in the jail> [cargo arguments] — build as builder.
cargo_build() {
    _d=$1
    shift
    as_user builder sh -c "cd $_d && HOME=/home/builder cargo build --release $*"
}

# rust_cleanup <folder in the jail> — remove Rust and the build folder (inside the jail).
rust_cleanup() {
    $AS_ROOT pkg -j "$JAIL" delete -y rust
    in_jail rm -rf "$1/target"
}
