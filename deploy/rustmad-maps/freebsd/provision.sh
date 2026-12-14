#!/bin/sh
# rustmad-maps (maps component): built from this repository (git archive HEAD), the
# VersaTiles CLI (cargo), the client assets (fetch-assets), the rustmad_maps service.
# MAPS_TOML — a ready maps.toml (installer); installed as root:rustmad 640.
# RUSTMAD_UID — uid of the rustmad user, the same as in the download queue jail (it writes
# into /var/db/rustmad-maps through a nullfs share); none — any free uid.
# The service is enabled, not started: the installer writes the component token first
# (component_register → /usr/local/etc/rustmad/maps.token) and then starts it.
. "$REPO/deploy/provision-lib.sh"
need MAPS_TOML "maps.toml file"
SRC=/home/builder/rustmad
prebuilt || pkg_add rust
if [ -n "${RUSTMAD_UID:-}" ]; then
    user_add_uid "$RUSTMAD_UID" rustmad /var/db/rustmad-maps /usr/sbin/nologin
else
    user_add rustmad /var/db/rustmad-maps /usr/sbin/nologin
fi
if prebuilt; then
    install_bin rustmad-maps /usr/local/bin/rustmad-maps
    install_bin versatiles /usr/local/bin/versatiles
else
    user_add builder /home/builder /bin/sh -m
    in_jail rm -rf "$SRC"
    git -C "$REPO" archive --prefix=rustmad/ HEAD | as_user builder tar -xf - -C /home/builder
    cargo_build "$SRC" -p rustmad-maps
    as_user builder sh -c "HOME=/home/builder cargo install --locked versatiles@5.16.0 --root /home/builder/vt"
    in_jail install -m 755 "$SRC/target/release/rustmad-maps" /usr/local/bin/rustmad-maps
    in_jail install -m 755 /home/builder/vt/bin/versatiles /usr/local/bin/versatiles
fi
in_jail install -d -o rustmad -m 750 /var/db/rustmad-maps
# Downloads from the queue (fetch) land here: only this folder is shared with its jail.
in_jail install -d -o rustmad -m 750 /var/db/rustmad-maps/pbf
put /usr/local/etc/rustmad/maps.toml 640 root:rustmad < "$MAPS_TOML"
put /usr/local/etc/rc.d/rustmad_maps 755 < "$REPO/deploy/rustmad-maps/freebsd/rc.d/rustmad_maps"
# The client assets: from the image (an archive of <dir>/assets made by the image build),
# else downloaded (needs internet).
if prebuilt; then
    [ -s "$RUSTMAD_PREBUILT_DIR/maps-assets.tar" ] ||
        { echo "provision: prebuilt maps-assets.tar is missing" >&2; exit 1; }
    as_user rustmad tar -xf - -C /var/db/rustmad-maps < "$RUSTMAD_PREBUILT_DIR/maps-assets.tar"
else
    as_user rustmad /usr/local/bin/rustmad-maps fetch-assets /usr/local/etc/rustmad/maps.toml
fi
in_jail sysrc rustmad_maps_enable=YES >/dev/null
if ! prebuilt; then
    rust_cleanup "$SRC"
    in_jail rm -rf /home/builder/vt
fi
