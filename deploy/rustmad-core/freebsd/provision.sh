#!/bin/sh
# rustmad-core: built from this repository (git archive HEAD), the rustmad service.
# CORE_TOML — a ready rustmad.toml (installer/lib/config.sh); installed as root:rustmad 640.
. "$REPO/deploy/provision-lib.sh"
need CORE_TOML "rustmad.toml file"
SRC=/home/builder/rustmad
prebuilt || pkg_add rust
user_add rustmad /var/db/rustmad /usr/sbin/nologin
if prebuilt; then
    install_bin rustmad-core /usr/local/bin/rustmad-core
else
    user_add builder /home/builder /bin/sh -m
    in_jail rm -rf "$SRC"
    git -C "$REPO" archive --prefix=rustmad/ HEAD | as_user builder tar -xf - -C /home/builder
    cargo_build "$SRC" -p rustmad-core
    in_jail install -m 755 "$SRC/target/release/rustmad-core" /usr/local/bin/rustmad-core
fi
in_jail install -d -o rustmad -m 750 /var/db/rustmad /var/db/rustmad/library
put /var/db/rustmad/themes/terminal/theme.css 644 < "$REPO/themes/terminal/theme.css"
put /usr/local/etc/rustmad/rustmad.toml 640 root:rustmad < "$CORE_TOML"
put /usr/local/etc/rc.d/rustmad 755 < "$REPO/deploy/rustmad-core/freebsd/rc.d/rustmad"
svc_up rustmad
prebuilt || rust_cleanup "$SRC"
