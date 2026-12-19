# jail driver: native FreeBSD tools.
# ZFS dataset <pool>/rustmad/<service>, base.txz of the host version, config
# /etc/jail.conf.d/<env>.conf, vnet + epair on the host bridge, DHCP inside.
# RUSTMAD_BASE_TXZ — a local base.txz (OS image): used as is, never downloaded.
# Sylve does not see such a jail.

RUSTMAD_JAIL_POOL=${RUSTMAD_JAIL_POOL:-zroot}
RUSTMAD_JAIL_MNT=${RUSTMAD_JAIL_MNT:-/$RUSTMAD_JAIL_POOL/rustmad}
RUSTMAD_JAIL_CONF_DIR=${RUSTMAD_JAIL_CONF_DIR:-/etc/jail.conf.d}

_short() { printf '%s\n' "${1#rustmad-}"; }
_conf() { printf '%s/%s.conf\n' "$RUSTMAD_JAIL_CONF_DIR" "$1"; }
_dataset() { printf '%s/rustmad/%s\n' "$RUSTMAD_JAIL_POOL" "$(_short "$1")"; }
_path() { printf '%s/%s\n' "$RUSTMAD_JAIL_MNT" "$(_short "$1")"; }

# _bridge — the host bridge: RUSTMAD_JAIL_BRIDGE or the first interface of the bridge group.
_bridge() {
    [ -n "${RUSTMAD_JAIL_BRIDGE:-}" ] && { echo "$RUSTMAD_JAIL_BRIDGE"; return 0; }
    ifconfig -g bridge 2>/dev/null | head -1
}

# _free_epair — the first epair number from 50 not used on the host and in rustmad configs.
_free_epair() {
    _used=" $(ifconfig -l) $(cat "$RUSTMAD_JAIL_CONF_DIR"/rustmad-*.conf 2>/dev/null | tr -c 'a-z0-9' ' ') "
    _u=50
    while :; do
        case "$_used" in
            *" epair${_u}a "* | *" epair${_u}b "*) _u=$((_u + 1)) ;;
            *) echo "$_u"; return 0 ;;
        esac
    done
}

# _epair <env> — the epair number from the environment config.
_epair() { sed -n 's/.*vnet.interface = "epair\([0-9]*\)b".*/\1/p' "$(_conf "$1")"; }

backend_detect() { command -v jail >/dev/null 2>&1 && command -v zfs >/dev/null 2>&1; }

backend_create() {
    [ ! -f "$(_conf "$1")" ] || die 1 "jail: environment $1 already exists ($(_conf "$1"))"
    # A missing local base stops before anything is created or recorded.
    [ -z "${RUSTMAD_BASE_TXZ:-}" ] || [ -s "$RUSTMAD_BASE_TXZ" ] ||
        die 1 "jail: RUSTMAD_BASE_TXZ $RUSTMAD_BASE_TXZ is missing"
    _br=$(_bridge)
    [ -n "$_br" ] || die 1 "jail: the host has no bridge. Set RUSTMAD_JAIL_BRIDGE."
    # jail_enable=YES and an empty jail_list: the host starts all jails. An entry in jail_list
    # would narrow autostart to rustmad, and the previous jails would stop starting — refusal.
    _orig=${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}/jail_enable.orig
    if [ ! -f "$_orig" ] && [ "$(sysrc -n jail_enable 2>/dev/null)" = YES ] &&
        [ -z "$(sysrc -n jail_list 2>/dev/null | tr -d ' ')" ]; then
        die 1 "jail: the host has jail_enable=YES and an empty jail_list (autostart of all jails). List the jails in jail_list by hand and retry."
    fi
    backend_record "$1"
    # The parent dataset comes before the base cache: otherwise the .base folder takes the
    # mount point, and zfs does not mount the dataset into a non-empty folder.
    _parent=$RUSTMAD_JAIL_POOL/rustmad
    zfs list -H -o name "$_parent" >/dev/null 2>&1 ||
        as_root zfs create -p -o mountpoint="$RUSTMAD_JAIL_MNT" "$_parent" ||
        die 1 "jail: could not create the dataset $_parent"
    _ver=$(freebsd-version -u | sed 's/-p[0-9]*$//')
    _base=$RUSTMAD_JAIL_MNT/.base/$_ver/base.txz
    # OS image: the base system comes with the image (RUSTMAD_BASE_TXZ), nothing is fetched.
    if [ -n "${RUSTMAD_BASE_TXZ:-}" ]; then
        _base=$RUSTMAD_BASE_TXZ
    elif [ ! -s "$_base" ]; then
        as_root mkdir -p "$(dirname "$_base")"
        _try=0
        until as_root fetch -o "$_base" "https://download.freebsd.org/releases/$(uname -m)/$_ver/base.txz"; do
            _try=$((_try + 1))
            [ "$_try" -lt 3 ] || die 1 "jail: could not download base.txz $_ver"
            sleep "${RUSTMAD_POLL_SECS:-5}"
        done
    fi
    _p=$(_path "$1")
    _u=$(_free_epair)
    as_root zfs create -p -o mountpoint="$_p" "$(_dataset "$1")" || die 1 "jail: could not create the dataset $(_dataset "$1")"
    as_root mkdir -p "$_p/etc"
    as_root tar -xf "$_base" -C "$_p" || die 1 "jail: could not unpack base.txz into $_p"
    # The jail gets DNS by DHCP too; an offline host may have no resolv.conf.
    [ ! -f /etc/resolv.conf ] || as_root cp /etc/resolv.conf "$_p/etc/resolv.conf"
    as_root sysrc -f "$_p/etc/rc.conf" "ifconfig_epair${_u}b=SYNCDHCP" sendmail_enable=NONE >/dev/null
    # A MAC from the name (locally administered): a re-made jail keeps its DHCP lease, so
    # dnsmasq gives it its fixed address again (rustmad-core: 10.77.0.10).
    _mac=$(printf '%s' "$1" | cksum | awk '{ n = $1; printf "02:72:6d:%02x:%02x:%02x", int(n / 65536) % 256, int(n / 256) % 256, n % 256 }')
    as_root mkdir -p "$RUSTMAD_JAIL_CONF_DIR"
    as_root tee "$(_conf "$1")" >/dev/null <<CONF
$1 {
    host.hostname = "$1";
    path = "$_p";
    vnet;
    vnet.interface = "epair${_u}b";
    exec.prestart = "/sbin/ifconfig epair${_u} create up";
    exec.prestart += "/sbin/ifconfig $_br addm epair${_u}a";
    exec.prestart += "/sbin/ifconfig epair${_u}b ether $_mac";
    exec.created = "/sbin/devfs -m $_p/dev rule apply path bpf* unhide";
    exec.start = "/bin/sh /etc/rc";
    exec.stop = "/bin/sh /etc/rc.shutdown";
    exec.poststop = "/sbin/ifconfig epair${_u}a destroy";
    exec.clean;
    mount.devfs;
    # Rule 5 on FreeBSD 15 does not open bpf, and dhclient does not work without it:
    # exec.created opens bpf only for this environment; the host rules file is not changed.
    devfs_ruleset = 5;
    allow.raw_sockets;
    persist;
}
CONF
    # The original jail_enable goes into the journal: restore it when the last rustmad environment is gone.
    # Otherwise an empty jail_list with jail_enable=YES starts all jail.conf.d jails at boot.
    if [ ! -f "$_orig" ]; then
        as_root mkdir -p "$(dirname "$_orig")"
        sysrc -n jail_enable 2>/dev/null | as_root tee "$_orig" >/dev/null
    fi
    as_root sysrc jail_enable=YES >/dev/null
    as_root sysrc "jail_list+=$1" >/dev/null
}

backend_start() { as_root service jail start "$1" >/dev/null || die 1 "jail: could not start $1"; }
backend_stop() { as_root service jail stop "$1" >/dev/null || die 1 "jail: could not stop $1"; }

backend_status() {
    if jls -j "$1" >/dev/null 2>&1; then
        echo running
    elif [ -f "$(_conf "$1")" ]; then
        echo stopped
    else
        echo absent
    fi
}

backend_addr() {
    _u=$(_epair "$1")
    _n=0
    _limit=${RUSTMAD_WAIT_SECS:-120}
    while :; do
        _ip=$(as_root jexec "$1" ifconfig 2>/dev/null |
            awk -v i="epair${_u}b:" '/^[^ \t]/ { ifn = $1 } /^[ \t]+inet / && ifn == i { print $2; exit }')
        [ -n "$_ip" ] && { echo "$_ip"; return 0; }
        _n=$((_n + 1))
        [ "$_n" -lt "$_limit" ] || die 1 "service $1: no DHCP address in $_limit s"
        sleep 1
    done
}

backend_destroy() {
    backend_guard "$1"
    [ "$(backend_status "$1")" = running ] && backend_stop "$1"
    _ds=$(_dataset "$1")
    case "$_ds" in
        */rustmad/?*)
            # No dataset (creation interrupted) — nothing to remove.
            if zfs list -H -o name "$_ds" >/dev/null 2>&1; then
                # Just after the jail stops the dataset can be busy for a moment: try again. A
                # dying jail (its TCP connections close slowly) keeps it busy for minutes: the
                # last try unmounts it by force (our own dataset: backend_guard above).
                _try=0
                until as_root zfs destroy -r "$_ds"; do
                    _try=$((_try + 1))
                    if [ "$_try" -ge 3 ]; then
                        as_root zfs destroy -r -f "$_ds" || die 1 "jail: could not remove the dataset $_ds"
                        break
                    fi
                    sleep "${RUSTMAD_POLL_SECS:-2}"
                done
            fi
            # An empty mount point stays in the parent dataset.
            as_root rmdir "$(_path "$1")" 2>/dev/null || true
            ;;
        *) die 3 "refused: dataset $_ds is outside $RUSTMAD_JAIL_POOL/rustmad" ;;
    esac
    as_root rm -f "$(_conf "$1")"
    as_root sysrc "jail_list-=$1" >/dev/null
    _orig=${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}/jail_enable.orig
    if [ -z "$(sysrc -n jail_list 2>/dev/null | tr -d ' ')" ] && [ -f "$_orig" ]; then
        as_root sysrc "jail_enable=$(cat "$_orig")" >/dev/null
        as_root rm -f "$_orig"
    fi
    backend_forget "$1"
}

backend_list() {
    for _f in "$RUSTMAD_JAIL_CONF_DIR"/rustmad-*.conf; do
        [ -f "$_f" ] && basename "$_f" .conf
    done
    return 0
}

backend_exec() {
    _e=$1
    shift
    as_root jexec "$_e" "$@"
}

backend_root() { _path "$1"; }

# The jail name in the kernel equals the environment name (block in jail.conf.d).
backend_jail() { echo "$1"; }

# backend_ifname <env> — the host side of the environment's epair (pf filters on it).
backend_ifname() {
    _u=$(_epair "$1")
    [ -n "$_u" ] || die 1 "jail: no epair in the config of $1"
    echo "epair${_u}a"
}
