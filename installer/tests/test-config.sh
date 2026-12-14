#!/bin/sh
# config_write: rustmad.toml from the service addresses; tokens are created once and kept.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/config.sh"

f=$TMP/rustmad.toml
export QDRANT_URL=http://10.0.0.1:6333 KIWIX_URL=http://10.0.0.2:8080 WIKI_URL='' \
    PROVIDER_URL=http://10.0.0.9:11434 PROVIDER_MODEL=qwen3:8b EMBED_MODEL=nomic-embed-text \
    ZEROCLAW_URL=http://10.0.0.5:42617 ZEROCLAW_TOKEN=zc-secret BACKEND=sylve
config_write "$f"
v() { sed -n "s/^$1 = \"\\(.*\\)\"\$/\\1/p" "$f"; }
check "writes_qdrant" "$(v qdrant_url)" "http://10.0.0.1:6333"
check "writes_kiwix" "$(v kiwix_url)" "http://10.0.0.2:8080"
check "skips_empty_wiki" "$(grep -c '^wiki_url' "$f")" "0"
check "listen_localhost" "$(v listen)" "127.0.0.1:8090"
check "allowed_hosts" "$(grep '^allowed_hosts' "$f")" 'allowed_hosts = ["rustmad.home"]'
check "provider_section" "$(sed -n '/^\[provider\]/,/^\[/p' "$f" | grep -c 'base_url = "http://10.0.0.9:11434"\|model = "qwen3:8b"')" "2"
check "deploy_backend" "$(sed -n '/^\[deploy\]/,$p' "$f" | grep -c 'backend = "sylve"')" "1"
check "zeroclaw" "$(v zeroclaw_url) $(v zeroclaw_token)" "http://10.0.0.5:42617 zc-secret"
a=$(v api_token); o=$(v ops_token); g=$(v agent_ops_token)
ok=yes
for t in "$a" "$o" "$g"; do
    printf '%s' "$t" | grep -Eq '^[0-9a-f]{64}$' || ok=no
done
[ "$a" != "$o" ] && [ "$o" != "$g" ] && [ "$a" != "$g" ] || ok=no
check "generates_tokens" "$ok" "yes"
check "toml_mode_600_before_install" "$(stat -c %a "$f" 2>/dev/null || stat -f %Lp "$f")" "600"

export QDRANT_URL=http://10.0.0.3:6333 ZEROCLAW_TOKEN=
config_write "$f"
check "keeps_existing_tokens" "$(v api_token) $(v ops_token) $(v agent_ops_token)" "$a $o $g"
check "keeps_zeroclaw_token" "$(v zeroclaw_token)" "zc-secret"
check "updates_urls" "$(v qdrant_url)" "http://10.0.0.3:6333"

# The [mqtt] section: with MQTT_HOST it is written; the password is kept on a repeat.
export QDRANT_URL=http://10.0.0.3:6333 MQTT_HOST=10.10.0.151 MQTT_PASSWORD=mq-secret
config_write "$f"
mq() { sed -n '/^\[mqtt\]/,/^\[/p' "$f" | sed -n "s/^$1 = \(.*\)\$/\1/p"; }
check "mqtt_section" "$(mq host) $(mq port) $(mq user) $(mq password)" '"10.10.0.151" 1883 "rustmad" "mq-secret"'
MQTT_PASSWORD=
config_write "$f"
check "mqtt_keeps_password" "$(mq password)" '"mq-secret"'
check "keeps_tokens_with_mqtt" "$(v api_token)" "$a"
MQTT_HOST=
config_write "$f"
check "no_mqtt_host_no_section" "$(grep -c '^\[mqtt\]' "$f")" "0"

# The [web] section: with WEB_URL it is written; on a repeat without WEB_URL the address is kept.
export QDRANT_URL=http://10.0.0.3:6333 WEB_URL=http://searx.home:8888
config_write "$f"
wb() { sed -n '/^\[web\]/,/^\[/p' "$f" | sed -n "s/^$1 = \(.*\)\$/\1/p"; }
check "web_section" "$(wb searxng_url)" '"http://searx.home:8888"'
WEB_URL=
config_write "$f"
check "web_keeps_url" "$(wb searxng_url)" '"http://searx.home:8888"'
check "keeps_tokens_with_web" "$(v api_token)" "$a"
WEB_URL=off
config_write "$f"
check "web_off_no_section" "$(grep -c '^\[web\]' "$f")" "0"
WEB_URL='http://x"y'
check "web_quote_exit_2" "$( (config_write "$TMP/w.toml") >/dev/null 2>&1; echo $?)" "2"
WEB_URL=

# Application language: [ui] lang. No UI_LANG — the previous one from the file, else en.
uil() { sed -n '/^\[ui\]/,/^\[/p' "$f" | sed -n 's/^lang = "\(.*\)"$/\1/p'; }
export UI_LANG=
rm -f "$f"; config_write "$f"
check "ui_lang_default_en" "$(uil)" "en"
export UI_LANG=ru
config_write "$f"
check "ui_lang_ru" "$(uil)" "ru"
export UI_LANG=
config_write "$f"
check "ui_lang_kept" "$(uil)" "ru"
export UI_LANG=xx
( config_write "$f" ) 2>/dev/null && r=written || r=refused
check "ui_lang_bad_refused" "$r" "refused"
export UI_LANG=

# --yes without --lang: the language is not set (the previous one stays); with --lang — that one.
. "$INSTALLER_LIB/ui.sh"
check "ui_lang_yes_keeps" "$(UI_YES=1 UI_LANG= ui_lang)" ""
check "ui_lang_flag" "$(UI_YES=1 UI_LANG=de ui_lang)" "de"

export QDRANT_URL=
check "needs_qdrant_exit_2" "$( (config_write "$TMP/x.toml") >/dev/null 2>&1; echo $?)" "2"
# llama.cpp: embeddings on base_url, chat on chat_base_url.
(QDRANT_URL=http://10.0.0.1:6333 CHAT_PROVIDER_URL=http://10.0.0.9:8080 MODELS_DIR=/var/db/rustmad/models config_write "$TMP/chat.toml")
check "models_dir" "$(sed -n '/^\[provider\]/,/^\[/p' "$TMP/chat.toml" | grep -c '^models_dir = "/var/db/rustmad/models"$')" "1"
check "no_models_dir_by_default" "$(grep -c '^models_dir' "$f")" "0"
check "chat_base_url" "$(sed -n '/^\[provider\]/,/^\[/p' "$TMP/chat.toml" | grep -c '^chat_base_url = "http://10.0.0.9:8080"$')" "1"
check "no_chat_base_url_by_default" "$(grep -c '^chat_base_url' "$f")" "0"

finish

