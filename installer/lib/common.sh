# Общие функции установщика rustmad. POSIX sh (FreeBSD /bin/sh).

# log <текст> — сообщение в stderr.
log() { printf '%s\n' "$*" >&2; }

# die <код> <текст> — ошибка и выход.
die() {
    _code=$1
    shift
    printf 'rustmad-installer: %s\n' "$*" >&2
    exit "$_code"
}

# as_root <команда...> — с правами root: doas, если не root.
# RUSTMAD_AS_ROOT задан — его значение (пусто — без повышения; для тестов).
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

# json_get <ключ> < json — значение первого поля "ключ" (строка, число, true/false/null).
# Нет поля — код 1. Без jq: на хосте его нет.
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
