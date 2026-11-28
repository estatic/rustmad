# Запись rustmad.toml (PLAN-v4, задача 5). Формат — deploy/rustmad-core/freebsd/rustmad.toml.sample.
# Токены api/ops/agent — openssl rand -hex 32, один раз: повторный запуск их сохраняет.
# Файл пишется с правами 600; в джейл его ставит шаблон core (root:rustmad 640).

# _toml_get <файл> <ключ> — строковое значение верхнего уровня (до первой секции).
_toml_get() {
    [ -f "$1" ] || return 0
    sed -n '/^\[/q; s/^'"$2"' = "\(.*\)"$/\1/p' "$1"
}

# _toml_sec_get <файл> <секция> <ключ> — строковое значение ключа в секции [<секция>].
_toml_sec_get() {
    [ -f "$1" ] || return 0
    sed -n '/^\['"$2"'\]$/,/^\[/s/^'"$3"' = "\(.*\)"$/\1/p' "$1"
}

# _keep_or_new <файл> <ключ> — сохранённый токен или новый.
_keep_or_new() {
    _t=$(_toml_get "$1" "$2")
    [ -n "$_t" ] || _t=$(openssl rand -hex 32)
    printf '%s' "$_t" | grep -Eq '^[0-9a-f]{64}$' || die 1 "config: токен $2 не создан (openssl rand)"
    echo "$_t"
}

# config_write <файл> — из QDRANT_URL, KIWIX_URL, WIKI_URL, PROVIDER_URL, PROVIDER_MODEL,
# EMBED_MODEL, ZEROCLAW_URL, ZEROCLAW_TOKEN, BACKEND, MQTT_HOST, MQTT_PORT, MQTT_PASSWORD, WEB_URL.
# Пустые необязательные — не пишутся. Нет MQTT_HOST — нет раздела [mqtt] (компоненты без шины).
# WEB_URL — адрес SearXNG ([web] searxng_url); пусто — прежний из файла; off — раздела нет.
# UI_LANG — язык приложения ([ui] lang: ru, en, pl, de); пусто — прежний из файла, иначе ru.
config_write() {
    [ -n "${QDRANT_URL:-}" ] || die 2 "config: нужен QDRANT_URL"
    [ -n "${PROVIDER_URL:-}" ] || die 2 "config: нужен PROVIDER_URL (провайдер LLM)"
    _api=$(_keep_or_new "$1" api_token) || exit 1
    _ops=$(_keep_or_new "$1" ops_token) || exit 1
    _agent=$(_keep_or_new "$1" agent_ops_token) || exit 1
    _zt=${ZEROCLAW_TOKEN:-$(_toml_get "$1" zeroclaw_token)}
    _mp=${MQTT_PASSWORD:-$(_toml_sec_get "$1" mqtt password)}
    # Значения идут в TOML в кавычках: кавычка или обратная черта сломают файл.
    printf '%s' "${MQTT_HOST:-}$_mp" | grep -q '["\\]' && die 2 "config: кавычка или обратная черта в MQTT_HOST или пароле MQTT"
    _web=${WEB_URL:-$(_toml_sec_get "$1" web searxng_url)}
    _lang=${UI_LANG:-$(_toml_sec_get "$1" ui lang)}
    _lang=${_lang:-ru}
    case $_lang in
        ru | en | pl | de) ;;
        *) die 2 "config: язык $_lang не поддерживается (ru, en, pl, de)" ;;
    esac
    [ "$_web" = off ] && _web=""
    printf '%s' "$_web" | grep -q '["\\]' && die 2 "config: кавычка или обратная черта в WEB_URL"
    (
        umask 077
        {
            echo "# rustmad-core — записано установщиком rustmad (installer/install.sh)."
            echo 'listen = "127.0.0.1:8090"'
            echo 'allowed_hosts = ["rustmad.home"]'
            echo "api_token = \"$_api\""
            echo "ops_token = \"$_ops\""
            echo "agent_ops_token = \"$_agent\""
            echo 'library_dir = "/var/db/rustmad/library"'
            echo
            echo "qdrant_url = \"$QDRANT_URL\""
            [ -n "${KIWIX_URL:-}" ] && echo "kiwix_url = \"$KIWIX_URL\""
            [ -n "${WIKI_URL:-}" ] && echo "wiki_url = \"$WIKI_URL\""
            echo "embed_model = \"${EMBED_MODEL:-nomic-embed-text}\""
            [ -n "${ZEROCLAW_URL:-}" ] && echo "zeroclaw_url = \"$ZEROCLAW_URL\""
            [ -n "$_zt" ] && echo "zeroclaw_token = \"$_zt\""
            echo
            echo "[provider]"
            echo "base_url = \"$PROVIDER_URL\""
            echo "model = \"${PROVIDER_MODEL:-qwen3:8b}\""
            echo
            echo "[ui]"
            echo "lang = \"$_lang\""
            echo
            echo "[deploy]"
            echo "backend = \"${BACKEND:-sylve}\""
            if [ -n "${MQTT_HOST:-}" ]; then
                [ -n "$_mp" ] || die 2 "config: нужен пароль MQTT (MQTT_PASSWORD)"
                echo
                echo "[mqtt]"
                echo "host = \"$MQTT_HOST\""
                echo "port = ${MQTT_PORT:-1883}"
                echo 'user = "rustmad"'
                echo "password = \"$_mp\""
            fi
            if [ -n "$_web" ]; then
                echo
                echo "[web]"
                echo "searxng_url = \"$_web\""
            fi
        } > "$1.new"
    )
    mv "$1.new" "$1"
}
