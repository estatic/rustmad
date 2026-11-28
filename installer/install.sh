#!/bin/sh
# Установщик rustmad (PLAN-v4). Запуск на хосте FreeBSD из клона репозитория:
#   sh installer/install.sh                 — установка (диалоги bsddialog)
#   sh installer/install.sh add <svc>       — добавить службу
#   sh installer/install.sh remove <svc>    — удалить службу, созданную установщиком
#   sh installer/install.sh status          — службы и адреса
# Флаги: --lang=ru|en|pl|de --backend=sylve|jail|mock --services=a,b --yes --confirm=<svc> --no-reuse
#        --provider=external|local --provider-url=URL --provider-model=M --zeroclaw-url=URL
#        --mqtt-host=HOST — брокер MQTT для компонентов (раздел [mqtt] в rustmad.toml);
#        --mqtt-jail=JAIL — джейл брокера Mosquitto: создать учётную запись rustmad без вопроса
#        --searxng-url=URL — поиск в сети: SearXNG ([web] в rustmad.toml); off — выключить
# Секреты — только из окружения или диалога: ZEROCLAW_TOKEN, MQTT_PASSWORD, пароль Sylve (RUSTMAD_SYLVE_PASS_FILE).
# Коды выхода: 0 — успех; 1 — ошибка; 2 — ошибка аргументов; 3 — отказ по защите данных.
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
        -*) die 2 "неизвестный флаг: $a" ;;
        *) [ -z "$arg" ] || die 2 "лишний аргумент: $a"; arg=$a ;;
    esac
done
export UI_YES
[ -z "$opt_mqtt_jail" ] || [ -n "$opt_mqtt_host" ] || die 2 "--mqtt-jail нужен вместе с --mqtt-host"

# Префикс повышения прав для шаблонов provision.sh (как as_root).
if [ -n "${RUSTMAD_AS_ROOT+x}" ]; then
    PROV_AS_ROOT=$RUSTMAD_AS_ROOT
elif [ "$(id -u)" = 0 ]; then
    PROV_AS_ROOT=""
else
    PROV_AS_ROOT=doas
fi

cleanup() { command -v sylve_cleanup >/dev/null 2>&1 && sylve_cleanup; return 0; }
trap cleanup EXIT
# ash не вызывает trap EXIT по сигналу: токен Sylve не должен остаться в /tmp после Ctrl-C.
trap 'cleanup; exit 130' INT TERM

# --- бэкенд
default=$(backend_default)
backend_select "${opt_backend:-$default}"
if [ "$BACKEND" = jail ] && [ "$default" = sylve ]; then
    log "Внимание: на хосте есть Sylve. Джейл бэкенда jail не будет виден в Sylve."
    [ "$UI_YES" = 1 ] || [ "$cmd" = status ] || ui_msg "Внимание: на хосте есть Sylve. Джейл бэкенда jail не будет виден в Sylve."
fi
if [ "$cmd" != status ] && [ -z "$opt_backend" ]; then
    ui_yesno "Бэкенд развёртывания: $BACKEND. Продолжить?" yes || die 1 "отменено"
fi

# svc_env <svc> — имя новой среды; svc_legacy <svc> — имя существующей службы без префикса.
svc_env() { env_name "$1"; }
svc_legacy() { case $1 in core) echo rustmad ;; *) echo "$1" ;; esac; }
svc_port() { case $1 in qdrant) echo 6333 ;; llm) echo 11434 ;; core) echo 8090 ;; *) echo 8080 ;; esac; }

# find_existing <svc> — имя работающей или остановленной среды службы (своя или прежняя).
find_existing() {
    for _n in "$(svc_env "$1")" "$(svc_legacy "$1")"; do
        _st=$(backend_status "$_n") || exit 1
        [ "$_st" = absent ] || { echo "$_n"; return 0; }
    done
    return 0
}

# addr_of <env> — IPv4 среды; не IPv4 (вывод ifconfig из джейла) — ошибка.
addr_of() {
    _a=$(backend_addr "$1") || exit 1
    case $_a in
        "" | *[!0-9.]*) die 1 "среда $1: неверный адрес [$_a]" ;;
    esac
    echo "$_a"
}

# provision <шаблон> [VAR=знач...] — шаблон deploy/<шаблон>/freebsd/provision.sh в среде $ENV_NAME.
# Окружение чистое (env -i): секреты установщика не попадают в сборку чужих crate.
provision() {
    _t=$1
    shift
    _j=$(backend_jail "$ENV_NAME") || exit 1
    env -i PATH="$PATH" HOME="${HOME:-/}" JAIL="$_j" REPO="$REPO" AS_ROOT="$PROV_AS_ROOT" "$@" \
        sh "$DEPLOY/$_t/freebsd/provision.sh" || die 1 "шаблон $_t не выполнен в $ENV_NAME"
}

# Общая библиотека: nullfs ro библиотеки ядра в каталог shared СВОЕГО джейла Kiwix.
# В /etc/fstab строк нет: путь внутри джейла можно подменить ссылкой, а fstab
# монтирует без проверки и при сбое останавливает загрузку. При загрузке монтирует
# rc.d/rustmad_shares (до джейлов, с проверкой realpath) по журналу $STATE/shares:
# «<core> <kiwix> <источник> <назначение> nullfs ro,late 0 0».
STATE=${RUSTMAD_STATE_DIR:-/var/db/rustmad-installer}
RCD=${RUSTMAD_RCD:-/usr/local/etc/rc.d}
LIBEXEC=${RUSTMAD_LIBEXEC:-/usr/local/libexec}

# _no_link <путь> — каталог без ссылок в пути (realpath совпадает).
_no_link() { [ "$(as_root realpath "$1" 2>/dev/null)" = "$1" ]; }

share_library() {
    _c=$(backend_root "$1") || exit 1
    _k=$(backend_root "$2") || exit 1
    _src=$_c/var/db/rustmad/library
    _dst=$_k/var/db/kiwix/shared
    _line="$_src $_dst nullfs ro,late 0 0"
    grep -qxF "$1 $2 $_line" "$STATE/shares" 2>/dev/null && return 0
    if ! _no_link "$_src" || ! _no_link "$_dst"; then
        log "общая библиотека не подключена: в пути $_src или $_dst ссылка"
        return 0
    fi
    as_root mount -t nullfs -o ro "$_src" "$_dst" || { log "общая библиотека не подключена: mount nullfs не выполнен"; return 0; }
    as_root mkdir -p "$STATE"
    printf '%s %s %s\n' "$1" "$2" "$_line" | as_root tee -a "$STATE/shares" >/dev/null
    # Монтирование при загрузке: скрипт хоста, до запуска джейлов.
    as_root mkdir -p "$RCD" "$LIBEXEC"
    as_root install -m 555 "$REPO/deploy/host/rustmad-shares.sh" "$LIBEXEC/rustmad-shares.sh"
    as_root install -m 555 "$REPO/deploy/host/rc.d/rustmad_shares" "$RCD/rustmad_shares"
    as_root sysrc rustmad_shares_enable=YES >/dev/null
}

# unshare_library <env> — снять монтирования, где участвует среда, и строки журнала.
# Строка /etc/fstab прежних версий (если есть) тоже убирается — точным совпадением.
unshare_library() {
    [ -f "$STATE/shares" ] || return 0
    grep -E "^([^ ]+ )?$1 " "$STATE/shares" | while read -r _a _b _line; do
        set -f
        # shellcheck disable=SC2086 # строка — поля через пробел
        set -- $_line
        set +f
        as_root umount "$2" 2>/dev/null || true
        # shellcheck disable=SC2016 # $1 и $2 раскрывает внутренний sh
        as_root sh -c 'if grep -qxF "$1" "$2"; then { grep -vxF "$1" "$2" || [ $? = 1 ]; } > "$2.new" && mv "$2.new" "$2"; fi' _ "$_line" "$FSTAB"
        # shellcheck disable=SC2016
        as_root sh -c '{ grep -vxF "$1" "$2" || [ $? = 1 ]; } > "$2.new" && mv "$2.new" "$2"' _ "$_a $_b $_line" "$STATE/shares"
    done
}

do_status() {
    for _s in $SERVICES; do
        _n=$(find_existing "$_s") || exit 1
        if [ -z "$_n" ]; then
            printf '%-12s нет\n' "$_s"
        else
            _st=$(backend_status "$_n") || exit 1
            _a=""
            [ "$_st" = running ] && { _a=$(addr_of "$_n") || exit 1; }
            printf '%-12s %-20s %-8s %s\n' "$_s" "$_n" "$_st" "$_a"
        fi
    done
}

do_remove() {
    [ -n "$arg" ] || die 2 "remove: укажите службу"
    deps_order "$arg" >/dev/null
    if [ "$UI_YES" = 1 ]; then
        [ "$opt_confirm" = "$arg" ] || die 2 "remove: при --yes нужно --confirm=$arg"
    else
        _c=$(ui_input "Удалить службу $arg вместе с данными? Введите имя службы для подтверждения." "")
        [ "$_c" = "$arg" ] || die 2 "remove: подтверждение не совпало"
    fi
    _e=$(svc_env "$arg")
    backend_guard "$_e"
    case $arg in kiwix | core) unshare_library "$_e" ;; esac
    backend_destroy "$_e"
    log "служба $arg ($_e) удалена"
}

do_install() {
    # Первый вопрос — язык приложения (для `add` — прежний из rustmad.toml).
    if [ "$cmd" = install ]; then
        UI_LANG=$(ui_lang) || die 1 "отмена"
        export UI_LANG
    fi
    if [ -n "$opt_services" ]; then
        _sel=$opt_services
    elif [ "$cmd" = add ]; then
        [ -n "$arg" ] || die 2 "add: укажите службу"
        _sel=$arg
    else
        _sel=$(ui_checklist "Выберите службы:" \
            qdrant "векторная база (нужна ядру)" on \
            kiwix "Kiwix: чтение ZIM" on \
            sausagewiki "вики" on \
            core "rustmad-core + nginx" on \
            llm "локальная LLM (ollama)" off)
    fi
    [ "$opt_provider" = local ] && _sel="$_sel llm"
    [ -n "$(printf '%s' "$_sel" | tr -d ' ,')" ] || die 2 "не выбрано ни одной службы"
    _order=$(deps_order "$_sel") || exit 2
    case " $_order " in
        *" core "*)
            if [ "$opt_provider" != local ] && [ -z "$opt_provider_url" ]; then
                case " $_order " in *" llm "*) opt_provider=local ;; esac
            fi
            if [ "$opt_provider" != local ] && [ -z "$opt_provider_url" ]; then
                opt_provider_url=$(ui_input "URL провайдера LLM (OpenAI-совместимый):" "")
                [ -n "$opt_provider_url" ] || die 2 "нужен --provider-url или --provider=local"
            fi
            ;;
    esac

    REPORT=""
    for _s in $_order; do
        _ex=$(find_existing "$_s") || exit 1
        # --no-reuse: только своя среда rustmad-<svc> считается существующей.
        [ "$opt_reuse" = 0 ] && [ "$_ex" != "$(svc_env "$_s")" ] && _ex=""
        if [ -n "$_ex" ] && ui_yesno "Служба $_s уже есть ($_ex). Переиспользовать?" yes; then
            ENV_NAME=$_ex
            _new=0
        else
            ENV_NAME=$(svc_env "$_s")
            [ "$(backend_status "$ENV_NAME")" = absent ] || die 1 "среда $ENV_NAME уже есть: удалите её или переиспользуйте"
            # Сборка ядра и модель LLM не помещаются в лимит Sylve 2 ГиБ — без лимитов.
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
        esac
        REPORT="$REPORT$(printf '%-12s %-20s %s:%s %s' "$_s" "$ENV_NAME" "$_addr" "$(svc_port "$_s")" "$([ "$_new" = 1 ] && echo создана || echo переиспользована)")
"
    done
    report
}

# install_core — rustmad.toml (мастер-копия у пользователя, 600), ядро, nginx, общая библиотека.
# shellcheck disable=SC2034 # переменные адресов читает config_write (lib/config.sh)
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
    # Токен — переменная оболочки без export: config_write её видит, дочерние процессы — нет.
    _zt=${ZEROCLAW_TOKEN:-}
    unset ZEROCLAW_TOKEN
    if [ -n "$ZEROCLAW_URL" ] && [ -z "$_zt" ]; then
        _zt=$(ui_password "Токен ZeroClaw (пусто — без ассистента):")
    fi
    ZEROCLAW_TOKEN=$_zt
    mqtt_setup
    mkdir -p "$(dirname "$CONF")"
    config_write "$CONF"
    provision rustmad-core CORE_TOML="$CONF"
    provision proxy KIWIX_ADDR="${_ka:-127.0.0.1}" WIKI_ADDR="${_wa:-127.0.0.1}"
    # Библиотека — только в свой джейл Kiwix (журнал установщика). Прежний рабочий
    # Kiwix не трогаем: строка fstab с чужим путём может остановить загрузку хоста.
    if [ -n "$_kv" ] && [ "$_kv" = "$(svc_env kiwix)" ] &&
        grep -qxF "$_kv" "$STATE/created" 2>/dev/null; then
        share_library "$ENV_NAME" "$_kv"
    fi
    return 0
}

# mqtt_setup — брокер MQTT для компонентов (--mqtt-host). Пароль: MQTT_PASSWORD, прежний
# из rustmad.toml, диалог (без эха) или новый. Учётная запись в брокере — только с --mqtt-jail
# или с «да» в диалоге (брокер общий: lib/components.sh, mqtt_account).
# shellcheck disable=SC2034 # MQTT_HOST, MQTT_PORT читает config_write (lib/config.sh)
mqtt_setup() {
    # Нет флага — прежний хост из rustmad.toml: повторная установка не стирает [mqtt].
    MQTT_HOST=${opt_mqtt_host:-$(_toml_sec_get "$CONF" mqtt host)}
    [ -n "$MQTT_HOST" ] || return 0
    MQTT_PORT=$(sed -n '/^\[mqtt\]$/,/^\[/s/^port = \([0-9][0-9]*\)$/\1/p' "$CONF" 2>/dev/null)
    _mp=${MQTT_PASSWORD:-}
    unset MQTT_PASSWORD
    [ -n "$_mp" ] || _mp=$(_toml_sec_get "$CONF" mqtt password)
    [ -n "$_mp" ] || _mp=$(ui_password "Пароль учётной записи MQTT rustmad (пусто — создать новый):")
    [ -n "$_mp" ] || _mp=$(openssl rand -hex 24)
    MQTT_PASSWORD=$_mp
    if [ -n "$opt_mqtt_jail" ]; then
        MQTT_CONFIRMED=1
        mqtt_account "$opt_mqtt_jail"
    else
        MQTT_CONFIRMED=0
        _mj=$(ui_input "Джейл брокера Mosquitto (пусто — брокер не менять):" "")
        [ -z "$_mj" ] || mqtt_account "$_mj"
    fi
}

report() {
    _core=${ADDR_core:-}
    printf '\nГотово. Службы:\n%s' "$REPORT"
    if [ -n "$_core" ]; then
        printf '\nОткройте: https://rustmad.home  https://kiwix.home  https://wiki.home\n'
        printf 'DNS: записи A rustmad.home, kiwix.home, wiki.home → %s\n' "$_core"
        printf 'Конфигурация и токены: %s (права 600; значения не печатаются)\n' "$CONF"
    fi
}

case $cmd in
    status) do_status ;;
    remove) do_remove ;;
    install | add) do_install ;;
esac
