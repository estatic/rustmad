#!/bin/sh
# ZeroClaw (the assistant): the binary (prebuilt in the OS image, else built at the pinned
# revision, same flags as deploy/docker/zeroclaw.Dockerfile), the rustmad skills, the
# zeroclaw service. Enabled, not started: the installer writes the config (core tokens),
# the proxy certificate and /etc/hosts first, then starts it.
. "$REPO/deploy/provision-lib.sh"
REV=6e83982340297d4682c5399792549ee9e2f275f0
SRC=/home/builder/zeroclaw
user_add zeroclaw /home/zeroclaw /usr/sbin/nologin -m
if prebuilt; then
    install_bin zeroclaw /usr/local/bin/zeroclaw
else
    pkg_add rust git
    user_add builder /home/builder /bin/sh -m
    in_jail rm -rf "$SRC"
    as_user builder git clone https://github.com/zeroclaw-labs/zeroclaw "$SRC"
    as_user builder git -C "$SRC" checkout "$REV"
    as_user builder sh -c "cd $SRC && HOME=/home/builder CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --bin zeroclaw"
    in_jail install -m 755 "$SRC/target/release/zeroclaw" /usr/local/bin/zeroclaw
fi
in_jail install -d -o zeroclaw -m 700 /home/zeroclaw/.zeroclaw
for s in nav:rustmad-navigator:navigator.md ops:rustmad-ops:ops.md review:rustmad-reviewer:reviewer.md; do
    b=${s%%:*}
    rest=${s#*:}
    put "/home/zeroclaw/.zeroclaw/shared/skills/$b/${rest%%:*}/SKILL.md" 644 zeroclaw < "$REPO/agent/skills/${rest#*:}"
done
put /usr/local/etc/rc.d/zeroclaw 755 < "$REPO/deploy/zeroclaw/freebsd/rc.d/zeroclaw"
in_jail sysrc zeroclaw_enable=YES >/dev/null
if ! prebuilt; then
    rust_cleanup "$SRC"
fi
