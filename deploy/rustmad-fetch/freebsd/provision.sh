#!/bin/sh
# rustmad-fetch (the download queue): built from this repository (git archive HEAD), curl from
# packages, the rustmad_fetch service.
# FETCH_TOML — a ready fetch.toml (installer); installed as root:rustmad 640.
# RUSTMAD_UID — uid of the rustmad user: the same in every component jail that this jail
# writes into (nullfs shares under /var/db/rustmad-fetch/data/<component>).
# The service is enabled, not started: the installer writes the component token first
# (component_register → /usr/local/etc/rustmad/fetch.token) and then starts it.
. "$REPO/deploy/provision-lib.sh"
need FETCH_TOML "fetch.toml file"
need RUSTMAD_UID "uid of the rustmad user"
SRC=/home/builder/rustmad
if prebuilt; then pkg_add curl; else pkg_add rust curl; fi
user_add_uid "$RUSTMAD_UID" rustmad /var/db/rustmad-fetch /usr/sbin/nologin
if prebuilt; then
    install_bin rustmad-fetch /usr/local/bin/rustmad-fetch
else
    user_add builder /home/builder /bin/sh -m
    in_jail rm -rf "$SRC"
    git -C "$REPO" archive --prefix=rustmad/ HEAD | as_user builder tar -xf - -C /home/builder
    cargo_build "$SRC" -p rustmad-fetch
    in_jail install -m 755 "$SRC/target/release/rustmad-fetch" /usr/local/bin/rustmad-fetch
fi
# No folder on the way to a mount point belongs to the service: it cannot swap a mount
# point for a link. It writes only its state and inside the mounted component folders.
in_jail install -d -o root -g rustmad -m 750 /var/db/rustmad-fetch
in_jail install -d -o rustmad -m 750 /var/db/rustmad-fetch/state
in_jail install -d -o root -m 755 /var/db/rustmad-fetch/data
put /usr/local/etc/rustmad/fetch.toml 640 root:rustmad < "$FETCH_TOML"
put /usr/local/etc/rc.d/rustmad_fetch 755 < "$REPO/deploy/rustmad-fetch/freebsd/rc.d/rustmad_fetch"
# Downloads over ssh need curl with sftp and scp (libssh2): a warning, not a refusal.
# shellcheck disable=SC2016 # sh inside the jail expands the variables
in_jail sh -c 'p=$(curl -V | sed -n "s/^Protocols://p"); case " $p " in *" sftp "*) case " $p " in *" scp "*) exit 0 ;; esac ;; esac; exit 1' ||
    echo "provision: warning: curl in the jail has no sftp/scp — downloads over ssh will fail" >&2
in_jail sysrc rustmad_fetch_enable=YES >/dev/null
prebuilt || rust_cleanup "$SRC"
