# Writing rustmad.toml. Format: deploy/rustmad-core/freebsd/rustmad.toml.sample.
# api/ops/agent tokens — openssl rand -hex 32, once: a re-run keeps them.
# The file is written with mode 600; the core template installs it in the jail (root:rustmad 640).

# _toml_get <file> <key> — a top-level string value (before the first section).
_toml_get() {
    [ -f "$1" ] || return 0
    sed -n '/^\[/q; s/^'"$2"' = "\(.*\)"$/\1/p' "$1"
}

# _toml_sec_get <file> <section> <key> — a string value of the key in [<section>].
_toml_sec_get() {
    [ -f "$1" ] || return 0
    sed -n '/^\['"$2"'\]$/,/^\[/s/^'"$3"' = "\(.*\)"$/\1/p' "$1"
}

# _keep_or_new <file> <key> — the saved token or a new one.
_keep_or_new() {
    _t=$(_toml_get "$1" "$2")
    [ -n "$_t" ] || _t=$(openssl rand -hex 32)
    printf '%s' "$_t" | grep -Eq '^[0-9a-f]{64}$' || die 1 "config: token $2 not created (openssl rand)"
    echo "$_t"
}

# config_write <file> — from QDRANT_URL, KIWIX_URL, WIKI_URL, PROVIDER_URL, PROVIDER_MODEL,
# EMBED_MODEL, ZEROCLAW_URL, ZEROCLAW_TOKEN, BACKEND, MQTT_HOST, MQTT_PORT, MQTT_PASSWORD, WEB_URL.
# Empty optional ones are not written. No MQTT_HOST — no [mqtt] section (components without the bus).
# WEB_URL — SearXNG address ([web] searxng_url); empty — the previous one from the file; off — no section.
# INDEX_BACKEND — search index ([index] backend: disk, qdrant); empty — the previous one, else qdrant.
# UI_LANG — application language ([ui] lang: en, ru, pl, de); empty — the previous one from the file, else en.
config_write() {
    [ -n "${QDRANT_URL:-}" ] || die 2 "config: QDRANT_URL is required"
    [ -n "${PROVIDER_URL:-}" ] || die 2 "config: PROVIDER_URL (LLM provider) is required"
    _api=$(_keep_or_new "$1" api_token) || exit 1
    _ops=$(_keep_or_new "$1" ops_token) || exit 1
    _agent=$(_keep_or_new "$1" agent_ops_token) || exit 1
    _zt=${ZEROCLAW_TOKEN:-$(_toml_get "$1" zeroclaw_token)}
    _mp=${MQTT_PASSWORD:-$(_toml_sec_get "$1" mqtt password)}
    # Values go into TOML in quotes: a quote or a backslash would break the file.
    printf '%s' "${MQTT_HOST:-}$_mp" | grep -q '["\\]' && die 2 "config: a quote or backslash in MQTT_HOST or the MQTT password"
    _web=${WEB_URL:-$(_toml_sec_get "$1" web searxng_url)}
    _lang=${UI_LANG:-$(_toml_sec_get "$1" ui lang)}
    _lang=${_lang:-en}
    case $_lang in
        ru | en | pl | de) ;;
        *) die 2 "config: language $_lang is not supported (en, ru, pl, de)" ;;
    esac
    [ "$_web" = off ] && _web=""
    _index=${INDEX_BACKEND:-$(_toml_sec_get "$1" index backend)}
    _index=${_index:-qdrant}
    case $_index in
        disk | qdrant) ;;
        *) die 2 "config: index $_index is not supported (disk, qdrant)" ;;
    esac
    printf '%s' "$_web" | grep -q '["\\]' && die 2 "config: a quote or backslash in WEB_URL"
    (
        umask 077
        {
            echo "# rustmad-core — written by the rustmad installer (installer/install.sh)."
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
            [ -n "${CHAT_PROVIDER_URL:-}" ] && echo "chat_base_url = \"$CHAT_PROVIDER_URL\""
            [ -n "${MODELS_DIR:-}" ] && echo "models_dir = \"$MODELS_DIR\""
            echo "model = \"${PROVIDER_MODEL:-qwen3:8b}\""
            echo
            echo "[ui]"
            echo "lang = \"$_lang\""
            echo
            echo "[index]"
            echo "backend = \"$_index\""
            echo 'dir = "/var/db/rustmad/index"'
            echo
            echo "[deploy]"
            echo "backend = \"${BACKEND:-sylve}\""
            if [ -n "${MQTT_HOST:-}" ]; then
                [ -n "$_mp" ] || die 2 "config: the MQTT password is required (MQTT_PASSWORD)"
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
