# SearXNG для поиска в сети (раздел [web] rustmad.toml). Пакет (py312-searxng-devel)
# ставится в джейл ZeroClaw только с согласия пользователя (сторонний код).
# Полные настройки по умолчанию в этом пакете — только в образце
# /usr/local/etc/searxng.yml.sample: use_default_settings не работает (нет ключей).

# searxng_settings <образец> <адрес> <порт> — настройки в stdout: образец, в разделе
# server — bind_address, port, новый secret_key (openssl rand -hex 32, не печатается),
# limiter: false (доступ только из LAN); в search.formats добавлен json (его читает ядро).
searxng_settings() {
    [ -f "$1" ] || die 2 "searxng: нет образца $1"
    printf '%s' "$2" | grep -Eq '^[0-9A-Za-z.:-]+$' || die 2 "searxng: неверный адрес $2"
    printf '%s' "$3" | grep -Eq '^[0-9]+$' || die 2 "searxng: неверный порт $3"
    _sk=$(openssl rand -hex 32)
    printf '%s' "$_sk" | grep -Eq '^[0-9a-f]{64}$' || die 1 "searxng: ключ не создан (openssl rand)"
    awk -v addr="$2" -v port="$3" -v key="$_sk" '
        /^[a-z_]+:/ { if (infmt && !hasjson) { print "    - json"; hasjson = 1 }
                      sec = $1; sub(":", "", sec); infmt = 0 }
        sec == "server" && /^  bind_address:/ { print "  bind_address: \"" addr "\""; next }
        sec == "server" && /^  port:/ { print "  port: " port; next }
        sec == "server" && /^  secret_key:/ { print "  secret_key: \"" key "\""; next }
        sec == "server" && /^  limiter:/ { print "  limiter: false"; next }
        sec == "search" && /^  formats:/ { infmt = 1; print; next }
        infmt && /^    - / { if ($2 == "json") hasjson = 1; print; next }
        infmt { if (!hasjson) print "    - json"; infmt = 0; hasjson = 1 }
        { print }
        END { if (infmt && !hasjson) print "    - json" }
    ' "$1"
}
