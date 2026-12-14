#!/bin/sh
# Proxy (nginx) in the rustmad-core jail: TLS, *.home domains, Kiwix and wiki addresses.
# KIWIX_ADDR, WIKI_ADDR — jail IPs (they replace the addresses in the repository nginx.conf).
. "$REPO/deploy/provision-lib.sh"
need KIWIX_ADDR "Kiwix jail IP"
need WIKI_ADDR "wiki jail IP"
D=$REPO/deploy/proxy/freebsd
pkg_add nginx
put /root/proxy/gen-cert.sh 755 < "$D/gen-cert.sh"
in_jail sh /root/proxy/gen-cert.sh
# Kept when present: node sync may have replaced it.
in_jail test -f /usr/local/etc/nginx/default-https.conf ||
    put /usr/local/etc/nginx/default-https.conf 644 < "$D/default-https.conf"
sed -e "s|proxy_pass http://10.10.0.212:8080;|proxy_pass http://$KIWIX_ADDR:8080;|" \
    -e "s|proxy_pass http://10.10.0.226:8080;|proxy_pass http://$WIKI_ADDR:8080;|" \
    "$D/nginx.conf" | put /usr/local/etc/nginx/nginx.conf 644
in_jail nginx -t
svc_up nginx
