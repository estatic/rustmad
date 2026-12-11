# The ZeroClaw config for the assistant jail (OS image), from agent/zeroclaw.toml.
# Tokens come from the environment (ZC_API_TOKEN, ZC_OPS_TOKEN) and reach awk through
# ENVIRON: never an argument (argv is visible to every user in ps).

# zeroclaw_config <template> <ollama|llamacpp> <provider url> <model> — the config to stdout.
# The gateway listens on the jail address without pairing: the image's jail network is
# internal (pf forwards only 80/443 to the proxy).
zeroclaw_config() {
    [ -n "${ZC_API_TOKEN:-}" ] && [ -n "${ZC_OPS_TOKEN:-}" ] || return 1
    _zalias=ollama.home
    [ "$2" = llamacpp ] && _zalias=llamacpp.local
    awk -v alias="$_zalias" -v uri="$3" -v model="$4" '
        /^\[providers\.models\.ollama\.home\]$/ { print "[providers.models." alias "]"; next }
        /^model_provider = "ollama\.home"/ { print "model_provider = \"" alias "\""; next }
        /^model = "@@CHAT_MODEL@@"/ { print "model = \"" model "\""; next }
        /^uri = / { print "uri = \"" uri "\""; next }
        /^url = "https:\/\/rustmad\.home\/mcp"/ {
            print "url = \"https://rustmad.home/mcp\""
            print "headers = { Authorization = \"Bearer " ENVIRON["ZC_API_TOKEN"] "\" }"
            next
        }
        /^url = "https:\/\/rustmad\.home\/mcp\/ops"/ {
            print "url = \"https://rustmad.home/mcp/ops\""
            print "headers = { Authorization = \"Bearer " ENVIRON["ZC_OPS_TOKEN"] "\" }"
            next
        }
        { print }
        END {
            print ""
            print "[gateway]"
            print "host = \"0.0.0.0\""
            print "port = 42617"
            print "require_pairing = false"
            print "allow_public_bind = true"
        }' "$1"
}
