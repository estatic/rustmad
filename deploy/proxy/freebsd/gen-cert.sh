#!/bin/sh
# Самоподписанный сертификат для proxy (PLAN-v2 E.2): одно имя на сертификат не нужно —
# SAN покрывает все домены. Ключ не покидает джейл.
# Запуск в джейле: sh gen-cert.sh [каталог] [дней]
# Повторный запуск не трогает готовый сертификат (удалите файлы, чтобы выпустить новый).
set -eu
dir=${1:-/usr/local/etc/nginx/tls}
days=${2:-825}
names="rustmad.home kiwix.home wiki.home"

if [ -s "$dir/home.crt" ] && [ -s "$dir/home.key" ]; then
    echo "exists: $dir/home.crt"
    exit 0
fi
install -d -m 755 "$dir"
san=""
for n in $names; do san="${san:+$san,}DNS:$n"; done
umask 077
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
    -days "$days" -subj "/CN=rustmad.home" \
    -addext "subjectAltName=$san" \
    -addext "basicConstraints=critical,CA:FALSE" \
    -addext "keyUsage=critical,digitalSignature" \
    -addext "extendedKeyUsage=serverAuth" \
    -keyout "$dir/home.key" -out "$dir/home.crt"
chmod 600 "$dir/home.key"
chmod 644 "$dir/home.crt"
openssl x509 -in "$dir/home.crt" -noout -subject -enddate -fingerprint -sha256
