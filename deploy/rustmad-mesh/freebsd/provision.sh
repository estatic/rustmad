#!/bin/sh
# rustmad-mesh (the mesh BBS): built from this repository (git archive HEAD), the
# rustmad_mesh service.
# MESH_TOML — a ready mesh.toml (installer); installed as root:rustmad 640.
# The service is enabled, not started: the installer writes the tokens, the proxy
# certificate and /etc/hosts first, then starts it.
. "$REPO/deploy/provision-lib.sh"
need MESH_TOML "mesh.toml file"
SRC=/home/builder/rustmad
prebuilt || pkg_add rust
user_add rustmad /var/db/rustmad-mesh /usr/sbin/nologin
if prebuilt; then
    install_bin rustmad-mesh /usr/local/bin/rustmad-mesh
else
    user_add builder /home/builder /bin/sh -m
    in_jail rm -rf "$SRC"
    git -C "$REPO" archive --prefix=rustmad/ HEAD | as_user builder tar -xf - -C /home/builder
    cargo_build "$SRC" -p rustmad-mesh
    in_jail install -m 755 "$SRC/target/release/rustmad-mesh" /usr/local/bin/rustmad-mesh
fi
in_jail install -d -o rustmad -m 750 /var/db/rustmad-mesh
put /usr/local/etc/rustmad/mesh.toml 640 root:rustmad < "$MESH_TOML"
put /usr/local/etc/rc.d/rustmad_mesh 755 < "$REPO/deploy/rustmad-mesh/freebsd/rc.d/rustmad_mesh"
in_jail sysrc rustmad_mesh_enable=YES >/dev/null
prebuilt || rust_cleanup "$SRC"
