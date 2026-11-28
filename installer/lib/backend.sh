# Выбор и загрузка бэкенда развёртывания (DESIGN-v1, «Бэкенды развёртывания»).
#
# Контракт драйвера installer/lib/backend/<имя>.sh. Аргумент — имя среды (env_name):
#   backend_detect                 0 — бэкенд доступен на хосте
#   backend_create <env>           среда: хранилище, сеть (DHCP), автозапуск
#   backend_start <env> / backend_stop <env>
#   backend_status <env>           running | stopped | absent
#   backend_addr <env>             IP среды
#   backend_destroy <env>          удалить среду и данные (только свои: backend_guard)
#   backend_list                   имена сред rustmad в бэкенде
#   backend_exec <env> <cmd...>    команда внутри среды
#   backend_root <env>             корень среды на хосте
#   backend_jail <env>             имя джейла в ядре (для jexec и шаблонов provision.sh)

BACKENDS="sylve jail mock"

# env_name <svc> — имя среды службы: rustmad-<svc> (префикс — RUSTMAD_NAME_PREFIX).
env_name() { printf '%s%s\n' "${RUSTMAD_NAME_PREFIX:-rustmad-}" "$1"; }

# backend_default — бэкенд по умолчанию: Sylve установлен и запущен → sylve, иначе jail.
backend_default() {
    if pkg info -e sylve >/dev/null 2>&1 && service sylve status >/dev/null 2>&1; then
        echo sylve
    else
        echo jail
    fi
}

# backend_select [имя] — ставит BACKEND и подключает драйвер. Пусто — backend_default.
backend_select() {
    _b=${1:-}
    [ -n "$_b" ] || _b=$(backend_default)
    case " $BACKENDS " in
        *" $_b "*) ;;
        *) die 2 "неизвестный бэкенд: $_b (есть: sylve, jail, mock)" ;;
    esac
    BACKEND=$_b
    export BACKEND
    # shellcheck disable=SC1090
    . "$INSTALLER_LIB/backend/$_b.sh"
}

_created_file() { printf '%s/created\n' "${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}"; }

# backend_record <env> — запомнить: среду создал установщик.
backend_record() {
    _f=$(_created_file)
    as_root mkdir -p "$(dirname "$_f")"
    grep -qxF "$1" "$_f" 2>/dev/null || printf '%s\n' "$1" | as_root tee -a "$_f" >/dev/null
}

# backend_forget <env> — убрать запись после удаления.
backend_forget() {
    _f=$(_created_file)
    [ -f "$_f" ] || return 0
    # Журнал принадлежит root (as_root): замена целиком под as_root.
    # shellcheck disable=SC2016 # $1 и $2 раскрывает внутренний sh
    as_root sh -c 'grep -vxF "$1" "$2" > "$2.new"; mv "$2.new" "$2"' _ "$1" "$_f"
}

# backend_guard <env> — удалять можно только своё: имя rustmad-* и запись в журнале.
# Иначе — выход с кодом 3. Существующие джейлы пользователя не удаляются никогда.
backend_guard() {
    case "$1" in
        rustmad-*) ;;
        *) die 3 "отказ: среда $1 создана не установщиком rustmad" ;;
    esac
    grep -qxF "$1" "$(_created_file)" 2>/dev/null ||
        die 3 "отказ: среды $1 нет в журнале установщика ($(_created_file))"
}
