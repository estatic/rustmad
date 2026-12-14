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
# Keep JAIL and AS_ROOT out of the environment of the commands: service(8) of FreeBSD 15
# reads JAIL and re-runs itself through jexec, which fails inside the jail
# ("jail not found") — package scripts and every `service` call. unset drops the export.
_jail=$JAIL
_as_root=$AS_ROOT
unset JAIL AS_ROOT
JAIL=$_jail
AS_ROOT=$_as_root

# need <VARIABLE> <purpose> — a required template variable.
need() {
    eval "_v=\${$1:-}"
    [ -n "$_v" ] || { echo "provision: variable $1 is required ($2)" >&2; exit 2; }
}

in_jail() { $AS_ROOT jexec "$JAIL" "$@"; }
as_user() {
    _u=$1
    shift
    $AS_ROOT jexec -U "$_u" "$JAIL" "$@"
}
# Local package repository (OS image, no network): RUSTMAD_PKG_REPO — a `pkg repo` folder
# on the host, JAIL_ROOT — the jail root on the host. The folder is mounted read-only into
# the jail for the template's run (unmounted at exit), the FreeBSD repository is off.
_repo_mnt=""
pkg_repo_setup() {
    [ -n "$_repo_mnt" ] && return 0
    need JAIL_ROOT "the jail root on the host (local package repository)"
    in_jail mkdir -p /var/cache/rustmad-pkg
    _repo_mnt=$JAIL_ROOT/var/cache/rustmad-pkg
    # The mount point must be the folder itself, not a link made inside the jail.
    [ "$($AS_ROOT realpath "$_repo_mnt")" = "$_repo_mnt" ] ||
        { echo "provision: $_repo_mnt is a link" >&2; exit 1; }
    # nosymfollow: no link inside the mount is followed. Then the mount table must show the
    # repository at exactly that path (a link swapped in between would mount elsewhere);
    # only then is it unmounted at exit.
    if mount -p | awk -v d="$_repo_mnt" '$2 == d { f = 1 } END { exit !f }'; then
        echo "provision: $_repo_mnt already has a mount" >&2
        exit 1
    fi
    $AS_ROOT mount -t nullfs -o ro,nosymfollow "$RUSTMAD_PKG_REPO" "$_repo_mnt" ||
        { echo "provision: the local package repository was not mounted" >&2; exit 1; }
    if ! mount -p | awk -v s="$RUSTMAD_PKG_REPO" -v d="$_repo_mnt" '$1 == s && $2 == d { f = 1 } END { exit !f }'; then
        # Mounted somewhere else (a link swapped in): unmount it at its real place.
        mount -p | awk -v s="$RUSTMAD_PKG_REPO" '$1 == s { print $2 }' | while read -r _elsewhere; do
            $AS_ROOT umount "$_elsewhere" 2>/dev/null || true
        done
        echo "provision: the local package repository is not mounted at $_repo_mnt" >&2
        exit 1
    fi
    trap '$AS_ROOT umount "$_repo_mnt" 2>/dev/null || true' EXIT
    echo 'FreeBSD: { enabled: no }' | put /usr/local/etc/pkg/repos/FreeBSD.conf 644
    echo 'rustmad: { url: "file:///var/cache/rustmad-pkg", enabled: yes }' |
        put /usr/local/etc/pkg/repos/rustmad.conf 644
    $AS_ROOT pkg -j "$JAIL" update -q -r rustmad
}

pkg_add() {
    if [ -z "${RUSTMAD_PKG_REPO:-}" ]; then
        $AS_ROOT pkg -j "$JAIL" install -y "$@"
        return
    fi
    pkg_repo_setup
    for _p; do
        [ -n "$($AS_ROOT pkg -j "$JAIL" rquery -r rustmad %n "$_p" 2>/dev/null)" ] ||
            { echo "provision: package $_p is not in the local repository" >&2; exit 1; }
    done
    $AS_ROOT pkg -j "$JAIL" install -y -r rustmad "$@"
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

# OS image: prebuilt binaries in RUSTMAD_PREBUILT_DIR (no Rust, no build in the jail).
prebuilt() { [ -n "${RUSTMAD_PREBUILT_DIR:-}" ]; }

# install_bin <name> <path in the jail> — a prebuilt binary from RUSTMAD_PREBUILT_DIR.
install_bin() {
    _bin=$RUSTMAD_PREBUILT_DIR/$1
    [ -s "$_bin" ] || { echo "provision: prebuilt binary $_bin is missing" >&2; exit 1; }
    put "$2" 755 < "$_bin"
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
