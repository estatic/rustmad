# Shared functions of the rustmad installer. POSIX sh (FreeBSD /bin/sh).

# log <text> — a message to stderr.
log() { printf '%s\n' "$*" >&2; }

# die <code> <text> — an error and exit.
die() {
    _code=$1
    shift
    printf 'rustmad-installer: %s\n' "$*" >&2
    exit "$_code"
}

# as_root <command...> — with root rights: doas if not root.
# RUSTMAD_AS_ROOT set — its value (empty — no elevation; for tests).
as_root() {
    if [ -n "${RUSTMAD_AS_ROOT+x}" ]; then
        if [ -n "$RUSTMAD_AS_ROOT" ]; then
            $RUSTMAD_AS_ROOT "$@"
        else
            "$@"
        fi
    elif [ "$(id -u)" = 0 ]; then
        "$@"
    else
        doas "$@"
    fi
}

# json_get <key> < json — the value of the first field "key" (string, number, true/false/null).
# No field — code 1. No jq: the host does not have it.
json_get() {
    awk -v k="$1" '
    BEGIN { RS = "\001"; found = 0 }
    {
        doc = $0
        pat = "\"" k "\""
        while ((i = index(doc, pat)) > 0) {
            rest = substr(doc, i + length(pat))
            if (match(rest, /^[ \t\r\n]*:[ \t\r\n]*/)) {
                rest = substr(rest, RLENGTH + 1)
                if (substr(rest, 1, 1) == "\"") {
                    rest = substr(rest, 2); out = ""
                    while (length(rest) > 0) {
                        c = substr(rest, 1, 1)
                        if (c == "\\") { out = out substr(rest, 2, 1); rest = substr(rest, 3); continue }
                        if (c == "\"") break
                        out = out c; rest = substr(rest, 2)
                    }
                    print out; found = 1; exit
                }
                if (match(rest, /^(-?[0-9][0-9.eE+-]*|true|false|null)/)) {
                    print substr(rest, 1, RLENGTH); found = 1; exit
                }
            }
            doc = substr(doc, i + 1)
        }
    }
    END { exit found ? 0 : 1 }'
}
