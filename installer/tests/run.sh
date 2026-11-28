#!/bin/sh
# Все тесты установщика: sh installer/tests/run.sh
here=$(cd "$(dirname "$0")" && pwd)
rc=0
for t in "$here"/test-*.sh; do
    echo "== $(basename "$t")"
    sh "$t" || rc=1
done
[ "$rc" -eq 0 ] && echo "ALL OK" || echo "SOME FAILED"
exit "$rc"
