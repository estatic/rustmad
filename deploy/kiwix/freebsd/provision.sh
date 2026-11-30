#!/bin/sh
# Kiwix: kiwix-tools, the kiwix_serve service, book sync from the rustmad library
# (kiwix-sync.sh, cron once a minute). The installer mounts the shared folder (nullfs, ro).
. "$REPO/deploy/provision-lib.sh"
D=$REPO/deploy/kiwix/freebsd
pkg_add kiwix-tools
user_add kiwix /var/db/kiwix /usr/sbin/nologin
in_jail install -d -o kiwix /var/db/kiwix /var/db/kiwix/zim
# The library mount point (nullfs from the host) is owned by root: the service cannot swap it for a link.
in_jail install -d -o root -m 755 /var/db/kiwix/shared
put /usr/local/etc/rc.d/kiwix_serve 755 < "$D/rc.d/kiwix_serve"
put /usr/local/libexec/kiwix-sync.sh 755 < "$D/kiwix-sync.sh"
echo "* * * * * kiwix /usr/local/libexec/kiwix-sync.sh" | put /etc/cron.d/kiwix-sync 644
# The rc script needs library.xml; an empty library is a valid start (kiwix-sync adds the books).
in_jail test -f /var/db/kiwix/library.xml ||
    echo '<library version="20110515"></library>' | put /var/db/kiwix/library.xml 644 kiwix
svc_up kiwix_serve "kiwix_serve_port=${KIWIX_PORT:-8080}"
