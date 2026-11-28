#!/bin/sh
# Proxy (nginx) в джейле rustmad-core: TLS, домены *.home, адреса Kiwix и вики.
# KIWIX_ADDR, WIKI_ADDR — IP джейлов (подставляются вместо адресов из nginx.conf репозитория).
. "$REPO/deploy/provision-lib.sh"
need KIWIX_ADDR "IP джейла Kiwix"
need WIKI_ADDR "IP джейла вики"
D=$REPO/deploy/proxy/freebsd
pkg_add nginx
put /root/proxy/gen-cert.sh 755 < "$D/gen-cert.sh"
in_jail sh /root/proxy/gen-cert.sh
sed -e "s|proxy_pass http://10.10.0.212:8080;|proxy_pass http://$KIWIX_ADDR:8080;|" \
    -e "s|proxy_pass http://10.10.0.226:8080;|proxy_pass http://$WIKI_ADDR:8080;|" \
    "$D/nginx.conf" | put /usr/local/etc/nginx/nginx.conf 644
in_jail nginx -t
svc_up nginx
