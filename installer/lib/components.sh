# Компоненты rustmad (контракт v1, docs/component-contract.md): реестр ядра, учётная запись MQTT.
#
# Окружение (переменные оболочки, секреты не экспортируются):
#   CORE_JAIL          — джейл ядра (имя в ядре FreeBSD, для jexec);
#   MQTT_JAIL          — джейл брокера Mosquitto (для component_unregister);
#   MQTT_PASSWORD      — пароль учётной записи `rustmad`;
#   MQTT_CONFIRMED=1   — брокер можно менять без вопроса (флаг --mqtt-jail);
#   COMPONENT_JAIL, COMPONENT_TOKEN_FILE [, COMPONENT_TOKEN_OWNER] — куда положить токен компонента;
#   COMPONENTS_TOML    — реестр в джейле ядра (по умолчанию /usr/local/etc/rustmad/components.toml);
#   MOSQUITTO_CONF     — конфиг брокера в его джейле (по умолчанию /usr/local/etc/mosquitto/mosquitto.conf).
#
# Секреты (токены, пароль) идут в джейл только через stdin: в argv и в вывод они не попадают.

_cjx() {
    _cj=$1
    shift
    as_root jexec "$_cj" "$@"
}

# _cput <джейл> <путь> <права> [владелец] < данные — файл в джейле: временный файл со
# случайным именем (mktemp, umask 077) рядом с целью, права, владелец, затем mv.
# Предсказуемого «.new» нет: ссылка на чужой файл не перехватит секрет, до chmod файл
# виден только root.
_cput() {
    # shellcheck disable=SC2016 # переменные раскрывает sh внутри джейла
    _cjx "$1" sh -c 'umask 077; d=$1; mkdir -p "$(dirname "$d")" && t=$(mktemp "$d.XXXXXX") || exit 1; if cat > "$t" && chmod "$2" "$t" && { [ -z "$3" ] || chown "$3" "$t"; } && mv -f "$t" "$d"; then exit 0; fi; rm -f "$t"; exit 1' _ "$2" "$3" "${4:-}"
}

_components_toml() { echo "${COMPONENTS_TOML:-/usr/local/etc/rustmad/components.toml}"; }

_valid_component_id() { printf '%s' "$1" | grep -Eqx '[a-z][a-z0-9-]{0,31}'; }

# base_url: http(s)://, только безопасные символы (строка идёт в TOML в кавычках).
_valid_base_url() { printf '%s' "$1" | grep -Eqx 'https?://[A-Za-z0-9.:/_-]+'; }

# _drop_component <id> — реестр из stdin без записи <id>; пустые строки убраны,
# записи разделены пустой строкой.
_drop_component() {
    awk -v id="$1" '
    function flush() { if (blk != "" && !skip) out = out (out == "" ? "" : "\n") blk; blk = ""; skip = 0 }
    /^\[\[component\]\]/ { flush() }
    /^[ \t]*$/ { next }
    { blk = blk $0 "\n"; if ($0 == "id = \"" id "\"") skip = 1 }
    END { flush(); printf "%s", out }'
}

# component_register <id> <base_url> — новый токен; запись в реестр ядра (640 root:rustmad);
# токен — в файл компонента (600), если задан COMPONENT_JAIL. Прежняя запись <id> заменяется.
component_register() {
    _valid_component_id "$1" || die 2 "компонент: неверный id [$1]: нужно [a-z][a-z0-9-]{0,31}"
    _valid_base_url "$2" || die 2 "компонент $1: неверный base_url (нужно http:// или https://, без кавычек и пробелов)"
    : "${CORE_JAIL:?CORE_JAIL — джейл ядра}"
    _tok=$(openssl rand -hex 32)
    printf '%s' "$_tok" | grep -Eqx '[0-9a-f]{64}' || die 1 "компонент $1: токен не создан (openssl rand)"
    _f=$(_components_toml)
    {
        _cjx "$CORE_JAIL" cat "$_f" 2>/dev/null | _drop_component "$1"
        printf '\n[[component]]\nid = "%s"\nbase_url = "%s"\ntoken = "%s"\n' "$1" "$2" "$_tok"
    } | _cput "$CORE_JAIL" "$_f" 640 root:rustmad || die 1 "компонент $1: реестр ядра не записан"
    if [ -n "${COMPONENT_JAIL:-}" ]; then
        : "${COMPONENT_TOKEN_FILE:?COMPONENT_TOKEN_FILE — файл токена в джейле компонента}"
        printf '%s\n' "$_tok" | _cput "$COMPONENT_JAIL" "$COMPONENT_TOKEN_FILE" 600 "${COMPONENT_TOKEN_OWNER:-}" ||
            die 1 "компонент $1: токен не записан в $COMPONENT_JAIL"
    fi
    _tok=""
    log "компонент $1 ($2) записан в реестр ядра; токен — в конфиге компонента (не печатается)."
    log "Ядро читает реестр при старте: перезапустите rustmad (service rustmad restart)."
}

# component_unregister <id> — убрать запись из реестра ядра; снять сохранённый манифест
# (пустой retain в rustmad/components/<id>/manifest из джейла брокера).
component_unregister() {
    _valid_component_id "$1" || die 2 "компонент: неверный id [$1]"
    : "${CORE_JAIL:?CORE_JAIL — джейл ядра}"
    _f=$(_components_toml)
    _cjx "$CORE_JAIL" cat "$_f" 2>/dev/null | _drop_component "$1" |
        _cput "$CORE_JAIL" "$_f" 640 root:rustmad || die 1 "компонент $1: реестр ядра не записан"
    if [ -n "${MQTT_JAIL:-}" ] && [ -n "${MQTT_PASSWORD:-}" ]; then
        # Пароль — в файле настроек mosquitto_pub (XDG_CONFIG_HOME), не в argv.
        # shellcheck disable=SC2016 # переменные раскрывает sh внутри джейла
        printf '%s\n' "-u rustmad" "-P $MQTT_PASSWORD" | _cjx "$MQTT_JAIL" sh -c 'umask 077; d=$(mktemp -d) || exit 1; cat > "$d/mosquitto_pub"; XDG_CONFIG_HOME=$d mosquitto_pub -h 127.0.0.1 -r -n -t "$1"; rc=$?; rm -rf "$d"; exit $rc' _ "rustmad/components/$1/manifest" ||
            die 1 "компонент $1: сохранённый манифест не снят (mosquitto_pub)"
    else
        log "компонент $1: нет MQTT_JAIL или пароля — сохранённый манифест не снят."
        log "Снимите вручную: mosquitto_pub -r -n -t rustmad/components/$1/manifest"
    fi
    log "компонент $1 убран из реестра ядра. Перезапустите rustmad."
}

# mqtt_account <джейл брокера> — пользователь `rustmad` (пароль MQTT_PASSWORD) и ACL
# `topic readwrite rustmad/#`; затем `service mosquitto reload`. Брокер общий: чужие строки
# не трогаем, добавляем только свои и только один раз. Нужно подтверждение: MQTT_CONFIRMED=1
# (флаг --mqtt-jail) или «да» в диалоге.
mqtt_account() {
    _mj=$1
    if [ "${MQTT_CONFIRMED:-0}" != 1 ]; then
        ui_yesno "Брокер MQTT в джейле $_mj общий. Добавить учётную запись rustmad (только темы rustmad/#) и перезагрузить mosquitto?" no || {
            log "MQTT: брокер не изменён (нет подтверждения)."
            return 0
        }
    fi
    [ -n "${MQTT_PASSWORD:-}" ] || die 2 "MQTT: нет пароля учётной записи rustmad"
    _mc=${MOSQUITTO_CONF:-/usr/local/etc/mosquitto/mosquitto.conf}
    _pf=$(_cjx "$_mj" sed -n 's/^password_file[[:space:]][[:space:]]*//p' "$_mc" | tail -n 1)
    _af=$(_cjx "$_mj" sed -n 's/^acl_file[[:space:]][[:space:]]*//p' "$_mc" | tail -n 1)
    [ -n "$_pf" ] && [ -n "$_af" ] ||
        die 1 "MQTT: в $_mc нет password_file или acl_file; настройки брокера не меняю"
    # Пароль — через stdin во временный файл в джейле; mosquitto_passwd -U хэширует его там.
    # shellcheck disable=SC2016 # переменные раскрывает sh внутри джейла
    printf 'rustmad:%s\n' "$MQTT_PASSWORD" | _cjx "$_mj" sh -c 'umask 077; pf=$1; t=$(mktemp) || exit 1; n=$(mktemp "$pf.XXXXXX") || { rm -f "$t"; exit 1; }; cat > "$t" && mosquitto_passwd -U "$t" && chmod "$(stat -c %a "$pf" 2>/dev/null || stat -f %Lp "$pf")" "$n" && chown "$(stat -c %u:%g "$pf" 2>/dev/null || stat -f %u:%g "$pf")" "$n" && { grep -v "^rustmad:" "$pf"; cat "$t"; } > "$n" && mv -f "$n" "$pf"; rc=$?; rm -f "$t" "$n"; exit $rc' _ "$_pf" ||
        die 1 "MQTT: пароль rustmad не записан"
    # shellcheck disable=SC2016 # переменные раскрывает sh внутри джейла
    _cjx "$_mj" sh -c 'grep -qx "user rustmad" "$1" || printf "\nuser rustmad\ntopic readwrite rustmad/#\n" >> "$1"' _ "$_af" ||
        die 1 "MQTT: ACL не записан"
    _cjx "$_mj" service mosquitto reload >/dev/null || die 1 "MQTT: mosquitto не перезагружен"
    log "MQTT: учётная запись rustmad готова (темы rustmad/#)."
}
