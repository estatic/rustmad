#!/bin/sh
# Тест kiwix-sync.sh без Kiwix: kiwix-manage — заглушка, пишет вызовы в журнал.
# Запуск: sh deploy/kiwix/freebsd/test-kiwix-sync.sh
set -u
here=$(dirname "$0")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/shared" "$tmp/zim"
cat > "$tmp/manage" <<EOF
#!/bin/sh
echo "\$*" >> "$tmp/calls"
case "\$2" in
add) case "\$3" in *bad*) echo "invalid zim" >&2; exit 1 ;; esac
    # Как настоящий kiwix-manage (pugixml): экранируются только & < " — ' и > как есть.
    n=\$(basename "\$3" | sed -e 's/&/\\&amp;/g' -e 's/</\\&lt;/g' -e 's/"/\\&quot;/g'); echo "  <book id=\"x\$(date +%N)\" path=\"shared/\$n\" title=\"t\"/>" >> "\$1" ;;
remove) grep -v "id=\"\$3\"" "\$1" > "\$1.new" && mv "\$1.new" "\$1" ;;
esac
EOF
chmod +x "$tmp/manage"
printf '<library version="20110515">\n  <book id="a" path="zim/old.zim"/>\n  <book id="g" path="shared/gone.zim" title="g"/>\n  <book id="z" path="zim/kept.zim"/>\n' > "$tmp/library.xml"
: > "$tmp/shared/old.zim"     # уже есть в другом каталоге — пропустить
: > "$tmp/shared/new.zim"     # новая книга — добавить
: > "$tmp/shared/notes.md"    # не ZIM — пропустить

run() { KIWIX_LIBRARY="$tmp/library.xml" KIWIX_SHARED="$tmp/shared" KIWIX_MANAGE="$tmp/manage" KIWIX_SYNC_FAILED="$tmp/failed" sh "$here/kiwix-sync.sh" >/dev/null 2>>"$tmp/err"; }
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }

run
check "removes the gone shared book, adds only the new one" "$(cat "$tmp/calls")" "$tmp/library.xml remove g
$tmp/library.xml add $tmp/shared/new.zim"
check "books outside the shared dir stay" "$(grep -c 'id="[az]"' "$tmp/library.xml")" "2"
run
check "second run changes nothing" "$(wc -l < "$tmp/calls" | tr -d ' ')" "2"

# Имя с & и пробелом: в library.xml оно экранировано. Книга есть — повторов нет.
: > "$tmp/calls"
: > "$tmp/shared/A&B c.zim"
run
run
check "escaped name added once" "$(grep -c "add" "$tmp/calls")" "1"
check "escaped name never removed" "$(grep -c "remove" "$tmp/calls")" "0"

# Имена с ' и > (kiwix-manage их не экранирует) и с < и ": книга есть — повторов нет.
: > "$tmp/calls"
: > "$tmp/shared/it's <a> \"q\".zim"
run
run
check "unescaped quote and > added once" "$(grep -c "add" "$tmp/calls")" "1"
check "quote name never removed" "$(grep -c "remove" "$tmp/calls")" "0"

# Битый ZIM: одно сообщение, повторов каждую минуту нет; файл изменился — новая попытка.
: > "$tmp/calls"
: > "$tmp/err"
printf 'x' > "$tmp/shared/bad.zim"
run
run
check "bad zim tried once" "$(grep -c "bad.zim" "$tmp/calls")" "1"
check "bad zim reported once" "$(grep -c "bad.zim" "$tmp/err")" "1"
printf 'xy' > "$tmp/shared/bad.zim"
run
check "changed bad zim retried" "$(grep -c "bad.zim" "$tmp/calls")" "2"
rm "$tmp/shared/bad.zim"
run
check "gone bad zim forgotten" "$(grep -c "bad.zim" "$tmp/failed")" "0"

# Общий каталог не смонтирован: ничего не удалять.
: > "$tmp/calls"
mv "$tmp/shared" "$tmp/shared.off"
run
check "no shared dir — no removals" "$(grep -c "remove" "$tmp/calls")" "0"
exit $fail
