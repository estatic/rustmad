# Драйвер sylve: жизненный цикл джейла — HTTP API Sylve (research/10),
# команды внутри — jexec. Секреты не попадают в argv: тело запроса — файл,
# заголовок Authorization — stdin curl (-H @-). Токен — в личном каталоге 700.

SYLVE_URL=${SYLVE_URL:-https://127.0.0.1:8181/api}
SYLVE_POOL=${SYLVE_POOL:-zroot}
SYLVE_SWITCH=${SYLVE_SWITCH:-aaa}
_SYLVE_DIR=$(mktemp -d "${TMPDIR:-/tmp}/rustmad-sylve.XXXXXX") || die 1 "Sylve: не создан временный каталог"
chmod 700 "$_SYLVE_DIR"
# Предел одного запроса к Sylve: зависший API не держит установщик.
SYLVE_TIMEOUT=${SYLVE_TIMEOUT:-60}

# sylve_logout — забыть токен. sylve_cleanup — удалить личный каталог (в trap установщика).
sylve_logout() { rm -f "$_SYLVE_DIR/token"; }
sylve_cleanup() { rm -rf "$_SYLVE_DIR"; }

_json_esc() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

# Объекты JSON-массива — по строке (ответы Sylve без вложенных массивов в элементах).
_objects() { awk 'BEGIN { RS = "\001" } { gsub(/\},[ \t\r\n]*\{/, "}\n{"); print }'; }

_sylve_login() {
    _pf=${RUSTMAD_SYLVE_PASS_FILE:-$HOME/.config/rustmad/sylve.pass}
    [ -r "$_pf" ] || die 1 "Sylve: нет файла пароля $_pf (RUSTMAD_SYLVE_PASS_FILE)"
    (
        umask 077
        printf '{"username":"%s","password":"%s","authType":"%s","remember":false}' \
            "$(_json_esc "${SYLVE_USER:-rustmad}")" "$(_json_esc "$(cat "$_pf")")" \
            "${SYLVE_AUTH_TYPE:-sylve}" > "$_SYLVE_DIR/login.json"
    )
    _code=$(curl -sk --max-time "$SYLVE_TIMEOUT" -o "$_SYLVE_DIR/out" -w '%{http_code}' -H 'Content-Type: application/json' \
        --data @"$_SYLVE_DIR/login.json" "$SYLVE_URL/auth/login")
    rm -f "$_SYLVE_DIR/login.json"
    [ "$_code" = 200 ] || die 1 "Sylve: вход не удался (HTTP $_code)"
    (umask 077; json_get token < "$_SYLVE_DIR/out" > "$_SYLVE_DIR/token") ||
        die 1 "Sylve: в ответе входа нет токена"
}

# _sylve <метод> <путь> [тело JSON] — запрос; ответ — в $_SYLVE_DIR/out.
# 401 — один повторный вход. 409 lifecycle_task_in_progress (Sylve ещё завершает
# старт или стоп) — ждать и повторить, до RUSTMAD_WAIT_SECS попыток.
# Не 2xx — ошибка. Ответ 2xx не JSON (Sylve отдаёт страницу UI на неизвестный адрес API —
# так было со старыми /jail/action/…, /jail/state/… в Sylve 0.3.1) — ошибка.
# Не вызывать в $(...): ответ — файл, die теряется в подоболочке.
_sylve() {
    _sylve_raw "$@"
    _sylve_check "$1" "$2"
}

# _sylve_check <метод> <путь> — итог _sylve_raw: 2xx с JSON — успех, иначе die.
_sylve_check() {
    case $_code in
        2??)
            case "$(tr -d ' \t\r\n' < "$_SYLVE_DIR/out" | head -c 1)" in
                '{' | '[') return 0 ;;
            esac
            die 1 "Sylve: $1 $2 — ответ не JSON (адреса API нет в этой версии Sylve?)"
            ;;
        401) die 1 "Sylve: доступ отклонён после повторного входа ($1 $2)" ;;
        *) die 1 "Sylve: $1 $2 — HTTP $_code: $(head -c 300 "$_SYLVE_DIR/out")" ;;
    esac
}

# _sylve_raw — запрос без проверки итога: код в $_code, ответ в $_SYLVE_DIR/out.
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

# _jail_find <env> — объект джейла из /jail/simple в _OBJ (пусто — нет такого).
# Результат — переменная, не вывод: ошибка API (die) не теряется в $(...).
_jail_find() {
    _sylve GET /jail/simple
    _OBJ=$(_objects < "$_SYLVE_DIR/out" | grep -F "\"name\":\"$1\"" | head -1)
}

# _ctid <env> — CTID джейла в _CT; нет джейла — ошибка.
_ctid() {
    _jail_find "$1"
    [ -n "$_OBJ" ] || die 1 "Sylve: нет джейла $1"
    _CT=$(printf '%s' "$_OBJ" | json_get ctId)
}

# _kname <ctid> — имя джейла в ядре (по пути корня).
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
        [ "$_n" -lt "$_limit" ] || die 1 "Sylve: джейл $1 не перешёл в $2 за $_limit попыток"
        sleep "${RUSTMAD_POLL_SECS:-1}"
    done
}

backend_detect() {
    _c=$(curl -sk --max-time "$SYLVE_TIMEOUT" -o /dev/null -w '%{http_code}' "$SYLVE_URL/auth/login" 2>/dev/null)
    [ -n "$_c" ] && [ "$_c" != 000 ]
}

backend_create() {
    _jail_find "$1"
    [ -z "$_OBJ" ] || die 1 "Sylve: джейл $1 уже есть"
    _ver=$(freebsd-version -u | sed 's/-p[0-9]*$//')
    _sylve GET /utilities/downloads
    _base=$(_objects < "$_SYLVE_DIR/out" | grep -F '"uType":"base-rootfs"' |
        grep -F "/$_ver/base.txz" | head -1 | json_get uuid) ||
        die 1 "Sylve: нет базы FreeBSD $_ver (base.txz). Скачайте её в Sylve: Utilities → Downloads."
    _sylve GET /jail/simple
    _max=$(grep -o '"ctId":[0-9]*' "$_SYLVE_DIR/out" | cut -d: -f2 | sort -n | tail -1)
    _ct=$((${_max:-99} + 1))
    # В журнал — до создания: сбой посередине (тайм-аут POST при созданном джейле)
    # не должен оставить среду, которую remove откажется удалять.
    backend_record "$1"
    # Лимиты: SYLVE_LIMITS=false снимает их (сборка core, модель llm не помещаются в 2 ГиБ).
    # Остатки удалённого джейла с тем же CTID (датасет ещё занят) — Sylve 409
    # jail_create_stale_artifacts_detected: следующий CTID, до 10 попыток.
    _try=0
    while :; do
        _body=$(printf '{"name":"%s","ctId":%s,"pool":"%s","type":"freebsd","base":"%s","switchName":"%s","dhcp":true,"slaac":false,"inheritIPv4":false,"inheritIPv6":false,"resourceLimits":%s,"cores":%s,"memory":%s,"startAtBoot":true,"startOrder":0,"cleanEnvironment":true,"allowedOptions":["allow.set_hostname","allow.raw_sockets","allow.socket_af","allow.reserved_ports","allow.mount.devfs"],"hooks":{"start":{"enabled":true,"script":"/bin/sh /etc/rc"},"stop":{"enabled":true,"script":"/bin/sh /etc/rc.shutdown"}}}' \
        "$1" "$_ct" "$SYLVE_POOL" "$_base" "$SYLVE_SWITCH" "${SYLVE_LIMITS:-true}" "${SYLVE_CORES:-2}" "${SYLVE_MEMORY:-2147483648}")
        _sylve_raw POST /jail "$_body"
        if [ "$_code" = 409 ] && grep -q jail_create_stale_artifacts_detected "$_SYLVE_DIR/out" &&
            [ "$_try" -lt 9 ]; then
            log "Sylve: CTID $_ct занят остатками удалённого джейла — беру $((_ct + 1))"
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

# backend_addr <env> — IPv4 на интерфейсе vnet (<имя>_net<N>b) после DHCP.
backend_addr() {
    _ctid "$1"
    _k=$(_kname "$_CT")
    [ -n "$_k" ] || die 1 "Sylve: джейл $1 не запущен"
    _n=0
    _limit=${RUSTMAD_WAIT_SECS:-120}
    while :; do
        _ip=$(as_root jexec "$_k" ifconfig 2>/dev/null |
            awk '/^[^ \t]/ { ifn = $1 } /^[ \t]+inet / && ifn ~ /_net[0-9]+b:$/ { print $2; exit }')
        [ -n "$_ip" ] && { echo "$_ip"; return 0; }
        _n=$((_n + 1))
        [ "$_n" -lt "$_limit" ] || die 1 "служба $1: нет адреса DHCP за $_limit с"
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
    # Sylve оставляет хостовую сторону epair на мосту. Убрать по описанию
    # «(<имя>) (<ctid>)»: так Sylve подписывает интерфейсы джейла — чужие не задеты.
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
    [ -n "$_k" ] || die 1 "Sylve: джейл $_e не запущен"
    as_root jexec "$_k" "$@"
}

backend_root() {
    _ctid "$1"
    echo "/$SYLVE_POOL/sylve/jails/$_CT"
}

# backend_jail <env> — имя джейла в ядре (Sylve даёт своё, например aaaez).
backend_jail() {
    _ctid "$1"
    _k=$(_kname "$_CT")
    [ -n "$_k" ] || die 1 "Sylve: джейл $1 не запущен"
    echo "$_k"
}
