# Драйвер jail: нативные средства FreeBSD (DESIGN-v1, решение 8 PLAN-v4).
# Датасет ZFS <пул>/rustmad/<служба>, база base.txz версии хоста, конфиг
# /etc/jail.conf.d/<env>.conf, vnet + epair на мосту хоста, DHCP внутри.
# Такой джейл не виден в Sylve.

RUSTMAD_JAIL_POOL=${RUSTMAD_JAIL_POOL:-zroot}
RUSTMAD_JAIL_MNT=${RUSTMAD_JAIL_MNT:-/$RUSTMAD_JAIL_POOL/rustmad}
RUSTMAD_JAIL_CONF_DIR=${RUSTMAD_JAIL_CONF_DIR:-/etc/jail.conf.d}

_short() { printf '%s\n' "${1#rustmad-}"; }
_conf() { printf '%s/%s.conf\n' "$RUSTMAD_JAIL_CONF_DIR" "$1"; }
_dataset() { printf '%s/rustmad/%s\n' "$RUSTMAD_JAIL_POOL" "$(_short "$1")"; }
_path() { printf '%s/%s\n' "$RUSTMAD_JAIL_MNT" "$(_short "$1")"; }

# _bridge — мост хоста: RUSTMAD_JAIL_BRIDGE или первый интерфейс группы bridge.
_bridge() {
    [ -n "${RUSTMAD_JAIL_BRIDGE:-}" ] && { echo "$RUSTMAD_JAIL_BRIDGE"; return 0; }
    ifconfig -g bridge 2>/dev/null | head -1
}

# _free_epair — первый номер epair от 50, не занятый на хосте и в конфигах rustmad.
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

# _epair <env> — номер epair из конфига среды.
_epair() { sed -n 's/.*vnet.interface = "epair\([0-9]*\)b".*/\1/p' "$(_conf "$1")"; }

backend_detect() { command -v jail >/dev/null 2>&1 && command -v zfs >/dev/null 2>&1; }

backend_create() {
    [ ! -f "$(_conf "$1")" ] || die 1 "jail: среда $1 уже есть ($(_conf "$1"))"
    _br=$(_bridge)
    [ -n "$_br" ] || die 1 "jail: на хосте нет моста (bridge). Задайте RUSTMAD_JAIL_BRIDGE."
    # jail_enable=YES и пустой jail_list: хост запускает все джейлы. Запись в jail_list
    # сузит автозапуск до rustmad, и прежние джейлы перестанут стартовать — отказ.
    _orig=${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}/jail_enable.orig
    if [ ! -f "$_orig" ] && [ "$(sysrc -n jail_enable 2>/dev/null)" = YES ] &&
        [ -z "$(sysrc -n jail_list 2>/dev/null | tr -d ' ')" ]; then
        die 1 "jail: на хосте jail_enable=YES и пустой jail_list (автозапуск всех джейлов). Перечислите джейлы в jail_list вручную и повторите."
    fi
    backend_record "$1"
    # Родительский датасет — до кеша базы: иначе каталог .base займёт точку
    # монтирования, и zfs не смонтирует датасет в непустой каталог.
    _parent=$RUSTMAD_JAIL_POOL/rustmad
    zfs list -H -o name "$_parent" >/dev/null 2>&1 ||
        as_root zfs create -p -o mountpoint="$RUSTMAD_JAIL_MNT" "$_parent" ||
        die 1 "jail: не удалось создать датасет $_parent"
    _ver=$(freebsd-version -u | sed 's/-p[0-9]*$//')
    _base=$RUSTMAD_JAIL_MNT/.base/$_ver/base.txz
    if [ ! -s "$_base" ]; then
        as_root mkdir -p "$(dirname "$_base")"
        _try=0
        until as_root fetch -o "$_base" "https://download.freebsd.org/releases/$(uname -m)/$_ver/base.txz"; do
            _try=$((_try + 1))
            [ "$_try" -lt 3 ] || die 1 "jail: не удалось скачать base.txz $_ver"
            sleep "${RUSTMAD_POLL_SECS:-5}"
        done
    fi
    _p=$(_path "$1")
    _u=$(_free_epair)
    as_root zfs create -p -o mountpoint="$_p" "$(_dataset "$1")" || die 1 "jail: не удалось создать датасет $(_dataset "$1")"
    as_root mkdir -p "$_p/etc"
    as_root tar -xf "$_base" -C "$_p" || die 1 "jail: не удалось распаковать base.txz в $_p"
    as_root cp /etc/resolv.conf "$_p/etc/resolv.conf"
    as_root sysrc -f "$_p/etc/rc.conf" "ifconfig_epair${_u}b=SYNCDHCP" sendmail_enable=NONE >/dev/null
    as_root mkdir -p "$RUSTMAD_JAIL_CONF_DIR"
    as_root tee "$(_conf "$1")" >/dev/null <<CONF
$1 {
    host.hostname = "$1";
    path = "$_p";
    vnet;
    vnet.interface = "epair${_u}b";
    exec.prestart = "/sbin/ifconfig epair${_u} create up";
    exec.prestart += "/sbin/ifconfig $_br addm epair${_u}a";
    exec.created = "/sbin/devfs -m $_p/dev rule apply path bpf* unhide";
    exec.start = "/bin/sh /etc/rc";
    exec.stop = "/bin/sh /etc/rc.shutdown";
    exec.poststop = "/sbin/ifconfig epair${_u}a destroy";
    exec.clean;
    mount.devfs;
    # Правило 5 на FreeBSD 15 не открывает bpf, а dhclient без него не работает:
    # bpf открывает exec.created только для этой среды, файл правил хоста не меняется.
    devfs_ruleset = 5;
    allow.raw_sockets;
    persist;
}
CONF
    # Исходное jail_enable — в журнал: вернуть, когда уйдёт последняя среда rustmad.
    # Иначе пустой jail_list с jail_enable=YES запустит при загрузке все джейлы jail.conf.d.
    if [ ! -f "$_orig" ]; then
        as_root mkdir -p "$(dirname "$_orig")"
        sysrc -n jail_enable 2>/dev/null | as_root tee "$_orig" >/dev/null
    fi
    as_root sysrc jail_enable=YES >/dev/null
    as_root sysrc "jail_list+=$1" >/dev/null
}

backend_start() { as_root service jail start "$1" >/dev/null || die 1 "jail: не удалось запустить $1"; }
backend_stop() { as_root service jail stop "$1" >/dev/null || die 1 "jail: не удалось остановить $1"; }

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
        [ "$_n" -lt "$_limit" ] || die 1 "служба $1: нет адреса DHCP за $_limit с"
        sleep 1
    done
}

backend_destroy() {
    backend_guard "$1"
    [ "$(backend_status "$1")" = running ] && backend_stop "$1"
    _ds=$(_dataset "$1")
    case "$_ds" in
        */rustmad/?*)
            # Датасета нет (создание прервано) — удалять нечего.
            if zfs list -H -o name "$_ds" >/dev/null 2>&1; then
                as_root zfs destroy -r "$_ds" || die 1 "jail: не удалось удалить датасет $_ds"
            fi
            # Пустая точка монтирования остаётся в родительском датасете.
            as_root rmdir "$(_path "$1")" 2>/dev/null || true
            ;;
        *) die 3 "отказ: датасет $_ds вне $RUSTMAD_JAIL_POOL/rustmad" ;;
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

# Имя джейла в ядре совпадает с именем среды (блок в jail.conf.d).
backend_jail() { echo "$1"; }
