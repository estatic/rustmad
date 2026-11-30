# SearXNG for web search (the [web] section of rustmad.toml). The package (py312-searxng-devel)
# goes into the ZeroClaw jail only with the user's consent (third-party code).
# In this package the full default settings are only in the sample
# /usr/local/etc/searxng.yml.sample: use_default_settings does not work (no keys).

# searxng_settings <sample> <address> <port> — settings to stdout: the sample, in the
# server section — bind_address, port, a new secret_key (openssl rand -hex 32, not printed),
# limiter: false (LAN access only); json added to search.formats (the core reads it).
searxng_settings() {
    [ -f "$1" ] || die 2 "searxng: no sample $1"
    printf '%s' "$2" | grep -Eq '^[0-9A-Za-z.:-]+$' || die 2 "searxng: bad address $2"
    printf '%s' "$3" | grep -Eq '^[0-9]+$' || die 2 "searxng: bad port $3"
    _sk=$(openssl rand -hex 32)
    printf '%s' "$_sk" | grep -Eq '^[0-9a-f]{64}$' || die 1 "searxng: key not created (openssl rand)"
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
