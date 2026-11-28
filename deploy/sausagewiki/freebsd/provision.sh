#!/bin/sh
# Sausagewiki: сборка из исходников (пакета нет), служба на IP джейла.
# WIKI_ADDR — IP джейла (по умолчанию служба слушает только 127.0.0.1).
# Архив скачивает и распаковывает builder внутри джейла; sha256 закреплена.
. "$REPO/deploy/provision-lib.sh"
need WIKI_ADDR "IP джейла вики"
REV=b034dcf61ab299f48b6dce4bad15745e31fc0bca
SHA=9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57
SRC=/home/builder/src-sw
pkg_add rust
user_add sausagewiki /var/db/sausagewiki /usr/sbin/nologin
user_add builder /home/builder /bin/sh -m
if ! in_jail test -x /usr/local/bin/sausagewiki; then
    as_user builder fetch -o /home/builder/sw.tar.gz "https://github.com/maghoff/sausagewiki/archive/$REV.tar.gz"
    # shellcheck disable=SC2016 # переменные раскрывает sh внутри джейла
    in_jail sh -c '[ "$(sha256 -q /home/builder/sw.tar.gz)" = "$1" ]' _ "$SHA" ||
        { echo "provision: sha256 архива Sausagewiki не совпала ($SHA)" >&2; exit 1; }
    as_user builder mkdir -p "$SRC"
    as_user builder tar -xf /home/builder/sw.tar.gz -C "$SRC" --strip-components 1
    cargo_build "$SRC"
    in_jail install -m 755 "$SRC/target/release/sausagewiki" /usr/local/bin/sausagewiki
fi
put /usr/local/etc/rc.d/sausagewiki 755 < "$REPO/deploy/sausagewiki/freebsd/rc.d/sausagewiki"
svc_up sausagewiki "sausagewiki_address=$WIKI_ADDR" sausagewiki_port=8080
rust_cleanup "$SRC"
