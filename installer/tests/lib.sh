# Общая обвязка тестов установщика: временный каталог, поддельные программы, проверки.
# Подключение: . "$(dirname "$0")/lib.sh"
set -u
TESTS=$(cd "$(dirname "$0")" && pwd)
INSTALLER=$(cd "$TESTS/.." && pwd)
INSTALLER_LIB=$INSTALLER/lib
export INSTALLER_LIB
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/bin"
TMPDIR=$TMP
export TMPDIR
PATH="$TMP/bin:$PATH"
export RUSTMAD_STATE_DIR="$TMP/state"
export RUSTMAD_AS_ROOT=""
fail=0

# check <имя> <получено> <ожидается>
check() {
    if [ "$2" = "$3" ]; then
        echo "ok   $1"
    else
        echo "FAIL $1: got [$2], want [$3]"
        fail=1
    fi
}

# fake <программа> <тело sh> — поддельная программа в PATH.
fake() {
    _name=$1
    shift
    printf '#!/bin/sh\n%s\n' "$*" > "$TMP/bin/$_name"
    chmod +x "$TMP/bin/$_name"
}

finish() { exit "$fail"; }
