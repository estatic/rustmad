#!/bin/sh
# Общая библиотека rustmad: nullfs ro библиотеки ядра в каталог shared джейла Kiwix.
# Запуск на хосте при загрузке (rc.d/rustmad_shares, до джейлов) и установщиком.
# Журнал: строки «<core> <kiwix> <источник> <назначение> nullfs ro,late 0 0».
#
# Безопасность: пути лежат внутри джейлов. Перед каждым mount — realpath источника
# и назначения; путь со ссылкой (подмена из джейла) — отказ и запись в syslog.
# При загрузке скрипт идёт до запуска джейлов: процессы джейла не успеют подменить путь.
# Сбой никогда не останавливает загрузку хоста (в отличие от строки в /etc/fstab).
journal=${1:-/var/db/rustmad-installer/shares}
[ -f "$journal" ] || exit 0
while read -r _core _kiwix src dst _rest; do
    [ -n "$dst" ] || continue
    if mount -p | awk -v d="$dst" '$2 == d { f = 1 } END { exit !f }'; then
        continue
    fi
    if [ -z "${RUSTMAD_SHARES_NOCHECK_DIR:-}" ] && { [ ! -d "$src" ] || [ ! -d "$dst" ]; }; then
        logger -t rustmad_shares "пропуск: нет каталога $src или $dst"
        continue
    fi
    if [ "$(realpath "$src" 2>/dev/null)" != "$src" ] || [ "$(realpath "$dst" 2>/dev/null)" != "$dst" ]; then
        logger -t rustmad_shares "отказ: в пути ссылка ($src -> $dst)"
        continue
    fi
    mount -t nullfs -o ro "$src" "$dst" || logger -t rustmad_shares "mount не выполнен: $src -> $dst"
done < "$journal"
exit 0
