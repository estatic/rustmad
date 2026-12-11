#!/bin/sh
# Sausagewiki: built from source (no package), the service on the jail IP.
# WIKI_ADDR — the jail IP (by default the service listens only on 127.0.0.1).
# builder downloads and unpacks the archive inside the jail; the sha256 is pinned.
. "$REPO/deploy/provision-lib.sh"
need WIKI_ADDR "wiki jail IP"
REV=b034dcf61ab299f48b6dce4bad15745e31fc0bca
SHA=9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57
SRC=/home/builder/src-sw
prebuilt || pkg_add rust
user_add sausagewiki /var/db/sausagewiki /usr/sbin/nologin
if prebuilt; then
    install_bin sausagewiki /usr/local/bin/sausagewiki
elif ! in_jail test -x /usr/local/bin/sausagewiki; then
    user_add builder /home/builder /bin/sh -m
    as_user builder fetch -o /home/builder/sw.tar.gz "https://github.com/maghoff/sausagewiki/archive/$REV.tar.gz"
    # shellcheck disable=SC2016 # sh inside the jail expands the variables
    in_jail sh -c '[ "$(sha256 -q /home/builder/sw.tar.gz)" = "$1" ]' _ "$SHA" ||
        { echo "provision: Sausagewiki archive sha256 mismatch ($SHA)" >&2; exit 1; }
    as_user builder mkdir -p "$SRC"
    as_user builder tar -xf /home/builder/sw.tar.gz -C "$SRC" --strip-components 1
    cargo_build "$SRC"
    in_jail install -m 755 "$SRC/target/release/sausagewiki" /usr/local/bin/sausagewiki
fi
put /usr/local/etc/rc.d/sausagewiki 755 < "$REPO/deploy/sausagewiki/freebsd/rc.d/sausagewiki"
svc_up sausagewiki "sausagewiki_address=$WIKI_ADDR" sausagewiki_port=8080
prebuilt || rust_cleanup "$SRC"
