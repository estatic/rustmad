#!/bin/sh
# rustmad-sync (node sync): built from this repository (git archive HEAD), the
# rustmad_sync service.
# SYNC_TOML — a ready sync.toml (installer); installed as root:rustmad 640.
# RUSTMAD_UID — uid of the rustmad user: the same as the jails whose folders are shared in
# (the download queue and maps; else the core), so received files are theirs.
# The service is enabled, not started: the installer writes the tokens, the shares and the
# peer file first, then starts it.
. "$REPO/deploy/provision-lib.sh"
need SYNC_TOML "sync.toml file"
SRC=/home/builder/rustmad
prebuilt || pkg_add rust
if [ -n "${RUSTMAD_UID:-}" ]; then
    user_add_uid "$RUSTMAD_UID" rustmad /var/db/rustmad-sync /usr/sbin/nologin
else
    user_add rustmad /var/db/rustmad-sync /usr/sbin/nologin
fi
if prebuilt; then
    install_bin rustmad-sync /usr/local/bin/rustmad-sync
else
    user_add builder /home/builder /bin/sh -m
    in_jail rm -rf "$SRC"
    git -C "$REPO" archive --prefix=rustmad/ HEAD | as_user builder tar -xf - -C /home/builder
    cargo_build "$SRC" -p rustmad-sync
    in_jail install -m 755 "$SRC/target/release/rustmad-sync" /usr/local/bin/rustmad-sync
fi
in_jail install -d -o rustmad -m 750 /var/db/rustmad-sync
# Mount points of the shared folders belong to root (the service cannot swap them for links).
in_jail install -d -o root -m 755 /var/db/rustmad-sync/kinds
put /usr/local/etc/rustmad/sync.toml 640 root:rustmad < "$SYNC_TOML"
put /usr/local/etc/rc.d/rustmad_sync 755 < "$REPO/deploy/rustmad-sync/freebsd/rc.d/rustmad_sync"
in_jail sysrc rustmad_sync_enable=YES >/dev/null
prebuilt || rust_cleanup "$SRC"
