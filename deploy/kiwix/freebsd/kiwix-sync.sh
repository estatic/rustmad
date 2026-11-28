#!/bin/sh
# kiwix-sync (rustmad v3 G.4): книги из общего каталога библиотеки rustmad → library.xml Kiwix.
# Каталог rustmad смонтирован в джейл Kiwix (nullfs, только чтение). kiwix-serve запущен
# с --monitorLibrary и сам подхватывает изменения library.xml.
# Регистрирует штатный kiwix-manage: он пишет полные метаданные книги.
# Книга, имя файла которой уже есть в library.xml (в любом каталоге), пропускается.
# Имена сравниваются после раскодирования XML: kiwix-manage (pugixml) экранирует
# только & < ", а ' и > пишет как есть.
# Книга, которую kiwix-manage не принял (битый ZIM), записана в $KIWIX_SYNC_FAILED
# («размер:mtime имя»): одно сообщение, новая попытка — когда файл изменится.
# Книга из общего каталога, файла которой больше нет (удалён в rustmad), убирается
# из library.xml. Книги из других каталогов не трогаются.
# Запуск из cron джейла Kiwix раз в минуту:
#   * * * * * kiwix /usr/local/libexec/kiwix-sync.sh
set -u
lib=${KIWIX_LIBRARY:-/var/db/kiwix/library.xml}
dir=${KIWIX_SHARED:-/var/db/kiwix/shared}
manage=${KIWIX_MANAGE:-kiwix-manage}
failed=${KIWIX_SYNC_FAILED:-/var/db/kiwix/sync-failed}
added=0
removed=0
# Общий каталог не смонтирован — не трогать library.xml: иначе все книги «пропали».
[ -d "$dir" ] || exit 0
# Атрибуты library.xml экранированы (&amp; и др.); имена файлов — нет.
xml_unescape() { printf '%s' "$1" | sed -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&quot;/"/g' -e "s/&apos;/'/g" -e "s/&#39;/'/g" -e 's/&amp;/\&/g'; }
work=$(mktemp -d "${TMPDIR:-/tmp}/kiwix-sync.XXXXXX") || exit 1
trap 'rm -rf "$work"' EXIT
pairs=$work/pairs
names=$work/names
: > "$pairs"
: > "$names"
if [ -f "$lib" ]; then
    base=$(dirname "$lib")
    # Пары «id путь» из записей <book id="…" path="…">; путь — относительно library.xml.
    sed -n 's/.*<book id="\([^"]*\)" path="\([^"]*\)".*/\1 \2/p' "$lib" > "$pairs"
    while read -r id path; do
        path=$(xml_unescape "$path")
        basename "$path" >> "$names"
        case "$path" in /*) abs=$path ;; *) abs=$base/$path ;; esac
        [ "$(dirname "$abs")" = "$dir" ] || continue
        [ -e "$abs" ] && continue
        if "$manage" "$lib" remove "$id"; then
            removed=$((removed + 1))
        else
            echo "kiwix-sync: cannot remove $id ($path)" >&2
        fi
    done < "$pairs"
fi
# Подпись файла: размер и время изменения. GNU stat -c (тесты) первым: GNU stat -f —
# статус файловой системы и не падает; на FreeBSD -c падает, работает stat -f.
sig() { stat -c '%s:%Y' "$1" 2>/dev/null || stat -f '%z:%m' "$1"; }
: > "$work/failed"
for f in "$dir"/*.zim; do
    [ -f "$f" ] || continue
    name=$(basename "$f")
    grep -qxF -- "$name" "$names" && continue
    line="$(sig "$f") $name"
    if [ -f "$failed" ] && grep -qxF -- "$line" "$failed"; then
        echo "$line" >> "$work/failed"
        continue
    fi
    if "$manage" "$lib" add "$f"; then
        added=$((added + 1))
    else
        echo "kiwix-sync: cannot add $f (next try when the file changes)" >&2
        echo "$line" >> "$work/failed"
    fi
done
# Только неудачи этого прохода: удалённые и принятые файлы уходят из списка.
cat "$work/failed" > "$failed" 2>/dev/null || echo "kiwix-sync: cannot write $failed" >&2
[ "$removed" -gt 0 ] && echo "kiwix-sync: removed $removed book(s)"
[ "$added" -gt 0 ] && echo "kiwix-sync: added $added book(s)"
exit 0
