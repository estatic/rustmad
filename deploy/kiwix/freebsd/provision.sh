#!/bin/sh
# Kiwix: kiwix-tools, служба kiwix_serve, синхронизация книг из библиотеки rustmad
# (kiwix-sync.sh, cron раз в минуту). Каталог shared монтирует установщик (nullfs, ro).
. "$REPO/deploy/provision-lib.sh"
D=$REPO/deploy/kiwix/freebsd
pkg_add kiwix-tools
user_add kiwix /var/db/kiwix /usr/sbin/nologin
in_jail install -d -o kiwix /var/db/kiwix /var/db/kiwix/zim
# Точка монтирования библиотеки (nullfs с хоста) — root: служба не подменит её ссылкой.
in_jail install -d -o root -m 755 /var/db/kiwix/shared
put /usr/local/etc/rc.d/kiwix_serve 755 < "$D/rc.d/kiwix_serve"
put /usr/local/libexec/kiwix-sync.sh 755 < "$D/kiwix-sync.sh"
echo "* * * * * kiwix /usr/local/libexec/kiwix-sync.sh" | put /etc/cron.d/kiwix-sync 644
# rc-скрипт требует library.xml; пустая библиотека — рабочий старт (книги добавит kiwix-sync).
in_jail test -f /var/db/kiwix/library.xml ||
    echo '<library version="20110515"></library>' | put /var/db/kiwix/library.xml 644 kiwix
svc_up kiwix_serve "kiwix_serve_port=${KIWIX_PORT:-8080}"
