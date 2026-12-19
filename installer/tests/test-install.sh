#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# The whole install.sh on the mock driver: fake templates (RUSTMAD_DEPLOY), fstab and mount in TMP.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"
. "$INSTALLER_LIB/backend/mock.sh"

export RUSTMAD_MOCK_DIR="$TMP/mock" RUSTMAD_MOCK_LOG="$TMP/mock.log" \
    RUSTMAD_DEPLOY="$TMP/deploy" RUSTMAD_CONFIG="$TMP/cfg/rustmad.toml" \
    RUSTMAD_FSTAB="$TMP/fstab" PROV="$TMP/prov.log" \
    RUSTMAD_RCD="$TMP/rcd" RUSTMAD_LIBEXEC="$TMP/libexec"
for s in qdrant llm mqtt kiwix sausagewiki rustmad-core proxy rustmad-fetch rustmad-maps rustmad-mesh zeroclaw; do
    mkdir -p "$RUSTMAD_DEPLOY/$s/freebsd"
    printf '#!/bin/sh\necho "%s JAIL=$JAIL WIKI_ADDR=${WIKI_ADDR:-} KIWIX_ADDR=${KIWIX_ADDR:-} CORE_TOML=${CORE_TOML:-} ZT=${ZEROCLAW_TOKEN:-none} UID=${RUSTMAD_UID:-} ENGINE=${LLM_ENGINE:-}" >> "%s"\n[ -z "${MAPS_TOML:-}" ] || cp "$MAPS_TOML" "%s"\n[ -z "${MESH_TOML:-}" ] || cp "$MESH_TOML" "%s"\n[ -z "${FETCH_TOML:-}" ] || cp "$FETCH_TOML" "%s"\n' "$s" "$TMP/prov.log" "$TMP/maps-seen.toml" "$TMP/mesh-seen.toml" "$TMP/fetch.toml.seen" \
        > "$RUSTMAD_DEPLOY/$s/freebsd/provision.sh"
done
fake pkg 'exit 1'
fake service 'exit 1'
# mount: a log; `mount -p` lists the nullfs mounts made so far (the installer checks them).
fake mount 'if [ "$1" = -p ]; then cat '"$TMP"'/mounted 2>/dev/null; exit 0; fi
echo "mount $*" >> '"$TMP"'/mount.log
# mount-misplaced: the mount lands elsewhere (a path changed during the mount).
[ "$1" = -t ] && [ -f '"$TMP"'/mount-misplaced ] && { echo "$5 /elsewhere nullfs $4 0 0" >> '"$TMP"'/mounted; exit 0; }
# mount-src-swapped: the source resolved elsewhere (a link swapped in during the mount).
[ "$1" = -t ] && [ -f '"$TMP"'/mount-src-swapped ] && { echo "/swapped $6 nullfs $4 0 0" >> '"$TMP"'/mounted; exit 0; }
[ "$1" = -t ] && echo "$5 $6 nullfs $4 0 0" >> '"$TMP"'/mounted
exit 0'
fake realpath 'echo "$1"'
fake sysrc "echo \"sysrc \$*\" >> $TMP/sysrc.log"
fake umount 'echo "umount $*" >> '"$TMP"'/mount.log
[ -f '"$TMP"'/umount-fails ] && exit 1
d=$(eval echo "\${$#}"); grep -v " $d " '"$TMP"'/mounted > '"$TMP"'/mounted.new 2>/dev/null; mv '"$TMP"'/mounted.new '"$TMP"'/mounted 2>/dev/null; exit 0'
: > "$RUSTMAD_FSTAB"
I="sh $INSTALLER/install.sh"
reset() { /bin/rm -rf "$TMP/mount-src-swapped" "$TMP/mount-misplaced" "$TMP/mounted" "$TMP/umount-fails" "$TMP/mount.log" "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_LOG" "$PROV" "$TMP/cfg" "$RUSTMAD_STATE_DIR"; : > "$RUSTMAD_FSTAB"; }
shares_n() { if [ -f "$RUSTMAD_STATE_DIR/shares" ]; then grep -c nullfs "$RUSTMAD_STATE_DIR/shares"; else echo 0; fi; }
conf() { sed -n "s/^$1 = \"\\(.*\\)\"\$/\\1/p" "$RUSTMAD_CONFIG"; }

$I --yes --backend=mock --index=qdrant --services=kiwix,sausagewiki,core --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "full_install_exit" "$?" "0"
check "create_order" "$(grep '^backend_create' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | tr '\n' ' ')" "rustmad-qdrant rustmad-kiwix rustmad-sausagewiki rustmad-core "
check "provision_order" "$(cut -d' ' -f1 "$PROV" | tr '\n' ' ')" "qdrant kiwix sausagewiki rustmad-core proxy "
q=$(backend_addr rustmad-qdrant); k=$(backend_addr rustmad-kiwix); w=$(backend_addr rustmad-sausagewiki)
check "conf_qdrant" "$(conf qdrant_url)" "http://$q:6333"
check "conf_kiwix" "$(conf kiwix_url)" "http://$k:8080"
check "conf_wiki" "$(conf wiki_url)" "http://$w:8080"
check "conf_provider" "$(sed -n 's/^base_url = "\(.*\)"$/\1/p' "$RUSTMAD_CONFIG")" "http://10.9.9.9:11434"
check "conf_mode_600" "$(stat -c %a "$RUSTMAD_CONFIG" 2>/dev/null || stat -f %Lp "$RUSTMAD_CONFIG")" "600"
check "wiki_gets_addr" "$(grep -c "^sausagewiki JAIL=rustmad-sausagewiki WIKI_ADDR=$w " "$PROV")" "1"
check "core_gets_toml" "$(grep -c "^rustmad-core JAIL=rustmad-core .*CORE_TOML=$RUSTMAD_CONFIG" "$PROV")" "1"
check "proxy_gets_addrs" "$(grep -c "^proxy JAIL=rustmad-core WIKI_ADDR=$w KIWIX_ADDR=$k " "$PROV")" "1"
lib="$RUSTMAD_MOCK_DIR/root/rustmad-core/var/db/rustmad/library $RUSTMAD_MOCK_DIR/root/rustmad-kiwix/var/db/kiwix/shared nullfs ro,late 0 0"
check "share_in_journal" "$(grep -cxF "rustmad-core rustmad-kiwix $lib" "$RUSTMAD_STATE_DIR/shares")" "1"
check "fstab_untouched" "$(grep -c nullfs "$RUSTMAD_FSTAB")" "0"
check "boot_script_installed" "$([ -f "$RUSTMAD_RCD/rustmad_shares" ] && [ -f "$RUSTMAD_LIBEXEC/rustmad-shares.sh" ] && echo yes)" "yes"
check "boot_script_enabled" "$(grep -c 'rustmad_shares_enable=YES' "$TMP/sysrc.log")" "1"
check "nullfs_mounted" "$(grep -c '^mount -t nullfs -o ro ' "$TMP/mount.log")" "1"
api=$(conf api_token)
check "report_has_no_secrets" "$(grep -cF "$api" "$TMP/out")" "0"
check "report_names_config" "$(grep -cF "$RUSTMAD_CONFIG" "$TMP/out")" "1"
case "$(cat "$TMP/out")" in *"https://rustmad.home"*"https://kiwix.home"*"https://wiki.home"*) r=yes ;; *) r=no ;; esac
check "report_urls" "$r" "yes"

# Re-install of the core: remove core and install it again — the same tokens, one fstab line.
$I remove core --yes --confirm=core --backend=mock > /dev/null 2>&1
check "remove_core_drops_fstab" "$(shares_n)" "0"
ZEROCLAW_TOKEN=zc-secret $I --yes --backend=mock --services=core --provider-url=http://10.9.9.9:11434 --zeroclaw-url=http://10.0.0.99:42617 > "$TMP/out2" 2>&1
check "rerun_core_provisioned" "$(grep -c '^rustmad-core ' "$PROV")" "2"
check "rerun_keeps_tokens" "$(conf api_token)" "$api"
check "fstab_never_touched" "$(grep -c . "$RUSTMAD_FSTAB")" "0"
check "rerun_fstab_once" "$(shares_n)" "1"
check "zeroclaw_token_in_config" "$(conf zeroclaw_token)" "zc-secret"
check "secret_not_in_template_env" "$(grep -c 'ZT=zc-secret' "$PROV")" "0"
# The Kiwix environment vanished outside the installer — remove still drops the fstab line.
/bin/rm -f "$RUSTMAD_MOCK_DIR/rustmad-kiwix"
$I remove kiwix --yes --confirm=kiwix --backend=mock > /dev/null 2>&1
check "remove_gone_env_drops_fstab" "$(shares_n)" "0"
reset
$I --yes --backend=mock --services=kiwix,core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1

$I remove kiwix --yes --backend=mock > /dev/null 2>&1
check "remove_needs_confirm" "$?" "2"
check "remove_without_confirm_keeps" "$(backend_status rustmad-kiwix)" "running"
$I remove kiwix --yes --confirm=kiwix --backend=mock > /dev/null 2>&1
check "remove_with_confirm" "$(grep -c '^backend_destroy rustmad-kiwix' "$RUSTMAD_MOCK_LOG")" "1"
check "remove_drops_fstab_line" "$(shares_n)" "0"
check "remove_unmounts" "$(grep -c '^umount ' "$TMP/mount.log")" "1"

reset
mkdir -p "$RUSTMAD_MOCK_DIR/root/qdrant"
echo running > "$RUSTMAD_MOCK_DIR/qdrant"
$I --yes --backend=mock --index=qdrant --services=core --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "reuse_existing_not_created" "$(grep -c '^backend_create rustmad-qdrant' "$RUSTMAD_MOCK_LOG")" "0"
check "reuse_existing_not_provisioned" "$(grep -c '^qdrant ' "$PROV")" "0"
check "reuse_existing_url" "$(conf qdrant_url)" "http://$(backend_addr qdrant):6333"
# A foreign (legacy) Kiwix — do not mount the shared library, do not touch fstab.
mkdir -p "$RUSTMAD_MOCK_DIR/root/kiwix"
echo running > "$RUSTMAD_MOCK_DIR/kiwix"
$I remove core --yes --confirm=core --backend=mock > /dev/null 2>&1
$I --yes --no-reuse --backend=mock --services=core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "foreign_kiwix_no_fstab" "$(shares_n)" "0"
check "foreign_kiwix_no_mount" "$(grep -c "root/kiwix" "$TMP/mount.log" 2>/dev/null || echo 0)" "0"
$I --yes --no-reuse --backend=mock --services=qdrant > /dev/null 2>&1
check "no_reuse_creates_new" "$(grep -c '^backend_create rustmad-qdrant' "$RUSTMAD_MOCK_LOG")" "1"
$I remove qdrant --yes --confirm=qdrant --backend=mock > /dev/null 2>&1
check "remove_own_after_no_reuse" "$(backend_status rustmad-qdrant)" "absent"
$I remove qdrant --yes --confirm=qdrant --backend=mock > /dev/null 2>&1
check "remove_foreign_refused" "$?" "3"
check "foreign_kept" "$(backend_status qdrant)" "running"

reset
$I --yes --backend=mock --services=core > "$TMP/out" 2>&1
check "needs_provider_exit_2" "$?" "2"
$I --yes --backend=mock --services=core --provider=local > /dev/null 2>&1
l=$(backend_addr rustmad-llm)
check "local_llm_installed" "$(grep -c '^llm ' "$PROV")" "1"
check "local_llm_url" "$(sed -n 's/^base_url = "\(.*\)"$/\1/p' "$RUSTMAD_CONFIG")" "http://$l:11434"

fake pkg 'exit 0'
fake service 'exit 0'
fake jls 'exit 1'
$I status --backend=jail > "$TMP/out" 2>&1
case "$(cat "$TMP/out")" in *"will not be visible in Sylve"*) r=yes ;; *) r=no ;; esac
check "jail_on_sylve_warns" "$r" "yes"
# The destination path is a link (realpath differs) — do not mount.
reset
fake realpath 'echo /etc'
$I --yes --backend=mock --services=kiwix,core --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "symlinked_target_refused" "$(shares_n)" "0"
fake realpath 'case "$1" in */library) echo /root ;; *) echo "$1" ;; esac'
reset
$I --yes --backend=mock --services=kiwix,core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "symlinked_source_refused" "$(shares_n)" "0"
fake realpath 'echo "$1"'
# The environment address is not IPv4 — refusal.
reset
fake_addr_dir=$RUSTMAD_MOCK_DIR/addr
$I --yes --backend=mock --services=qdrant > /dev/null 2>&1
echo '1.2.3.4;w /etc/x' > "$fake_addr_dir/rustmad-qdrant"
$I --yes --backend=mock --index=qdrant --services=core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "bad_addr_refused" "$?" "1"
$I --yes --backend=mock --services= > /dev/null 2>&1
check "empty_selection_exit_2" "$?" "2"
# Components: --mqtt-jail without --mqtt-host — argument error; --mqtt-host — the [mqtt] section,
# the broker is not changed without --mqtt-jail and without "yes".
reset
$I --yes --backend=mock --services=qdrant,core --provider-url=http://10.9.9.9:11434 --mqtt-jail=aaaea > /dev/null 2>&1
check "mqtt_jail_needs_host_exit_2" "$?" "2"
reset
fake jexec 'echo "jexec $*" >> '"$TMP"'/jexec.log'
MQTT_PASSWORD=mq-install-secret $I --yes --backend=mock --services=qdrant,core --provider-url=http://10.9.9.9:11434 --mqtt-host=10.10.0.151 > "$TMP/out" 2>&1
check "mqtt_host_writes_section" "$(sed -n '/^\[mqtt\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c '^host = "10.10.0.151"$')" "1"
check "mqtt_password_in_config" "$(grep -c '^password = "mq-install-secret"$' "$RUSTMAD_CONFIG")" "1"
check "mqtt_broker_untouched" "$(grep -c mosquitto "$TMP/jexec.log" 2>/dev/null || echo 0)" "0"
check "mqtt_password_not_printed" "$(grep -c mq-install-secret "$TMP/out")" "0"
# A re-install without --mqtt-host keeps [mqtt] (host and password).
$I remove core --yes --confirm=core --backend=mock > /dev/null 2>&1
$I --yes --backend=mock --services=core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "reinstall_rewrote_config" "$(grep -c '^\[provider\]' "$RUSTMAD_CONFIG")" "1"
check "reinstall_keeps_mqtt_host" "$(sed -n '/^\[mqtt\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c '^host = "10.10.0.151"$')" "1"
check "reinstall_keeps_mqtt_password" "$(grep -c '^password = "mq-install-secret"$' "$RUSTMAD_CONFIG")" "1"
$I --frobnicate > /dev/null 2>&1
check "unknown_flag_exit_2" "$?" "2"
# Maps needs the user's MQTT broker: refused before any jail is created.
reset
$I --yes --backend=mock --services=maps > "$TMP/out" 2>&1
check "maps_without_mqtt_exit_2" "$?" "2"
check "maps_without_mqtt_message" "$(grep -c 'MQTT broker' "$TMP/out")" "1"
check "maps_without_mqtt_no_jail" "$(grep -c '^backend_create' "$RUSTMAD_MOCK_LOG" 2>/dev/null || echo 0)" "0"
# Maps bring the download queue (fetch): its jail first, one uid, a rw share of the maps data.
reset
fake jexec 'echo "jexec $*" >> '"$TMP"'/jexec.log
case "$*" in *"pw groupshow"*) exit 1 ;; esac'
MQTT_PASSWORD=mq-secret $I --yes --backend=mock --services=core,maps --provider-url=http://10.9.9.9:11434 --mqtt-host=10.10.0.151 > "$TMP/out" 2>&1
check "maps_install_exit" "$?" "0"
check "maps_create_order" "$(grep '^backend_create' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | tr '\n' ' ')" "rustmad-core rustmad-fetch rustmad-maps "
check "fetch_uid" "$(grep -c '^rustmad-fetch .*UID=8090 ENGINE=$' "$PROV")" "1"
check "maps_uid_same" "$(grep -c '^rustmad-maps .*UID=8090 ENGINE=$' "$PROV")" "1"
check "fetch_started" "$(grep -c 'service rustmad_fetch start' "$TMP/jexec.log")" "1"
check "fetch_registered" "$(grep -c 'rustmad-fetch' "$TMP/out")" "1"
check "rw_share_journal" "$(grep -c 'rustmad-maps rustmad-fetch .*/var/db/rustmad-maps/pbf .*/var/db/rustmad-fetch/data/maps/pbf nullfs rw,late 0 0' "$RUSTMAD_STATE_DIR/shares")" "1"
check "rw_share_mounted" "$(grep -c 'mount -t nullfs -o rw ' "$TMP/mount.log")" "2"
check "rw_mount_point_root_owned" "$(grep -c 'install -d -o root -m 755 /var/db/rustmad-fetch/data/maps /var/db/rustmad-fetch/data/maps/pbf' "$TMP/jexec.log")" "1"
# ZIM downloads: the core library is shared with fetch (group with the fetch gid, 2770).
check "core_requester" "$(grep -c 'requesters = \["maps", "core"\]' "$TMP/fetch.toml.seen")" "1"
check "core_group_made" "$(grep -c 'pw groupadd rustmad-dl -g' "$TMP/jexec.log")" "1"
check "core_user_in_group" "$(grep -c 'pw groupmod rustmad-dl -m rustmad' "$TMP/jexec.log")" "1"
check "core_library_group" "$(grep -c 'chgrp -h rustmad-dl /var/db/rustmad/library' "$TMP/jexec.log")" "1"
check "core_library_mode" "$(grep -c 'chmod -h 2770 /var/db/rustmad/library' "$TMP/jexec.log")" "1"
check "core_share_journal" "$(grep -c 'rustmad-core rustmad-fetch .*/var/db/rustmad/library .*/var/db/rustmad-fetch/data/core/library nullfs rw,late 0 0' "$RUSTMAD_STATE_DIR/shares")" "1"
# Removing the fetch jail while its rw share does not unmount: refused, the jail stays.
touch "$TMP/umount-fails"
$I remove fetch --yes --confirm=fetch --backend=mock > "$TMP/out" 2>&1
check "remove_refused_when_mounted" "$?" "1"
check "remove_no_destroy" "$(grep -c '^backend_destroy rustmad-fetch' "$RUSTMAD_MOCK_LOG")" "0"
rm -f "$TMP/umount-fails"
$I remove fetch --yes --confirm=fetch --backend=mock > "$TMP/out" 2>&1
check "remove_after_umount" "$(grep -c '^backend_destroy rustmad-fetch' "$RUSTMAD_MOCK_LOG")" "1"
check "remove_drops_journal_line" "$(grep -c rustmad-fetch "$RUSTMAD_STATE_DIR/shares")" "0"
# A new fetch next to a running maps jail: the maps service is stopped around the share, the
# download folder is made by the rustmad user (no root chown that could follow a link).
: > "$TMP/jexec.log"
MQTT_PASSWORD=mq-secret $I --yes --backend=mock --services=fetch --mqtt-host=10.10.0.151 > "$TMP/out" 2>&1
check "fetch_alone_exit" "$?" "0"
check "maps_stopped_for_share" "$(grep -c 'service rustmad_maps stop' "$TMP/jexec.log")" "1"
check "maps_started_after_share" "$(grep -c 'service rustmad_maps start' "$TMP/jexec.log")" "1"
check "pbf_made_by_rustmad" "$(grep -c 'jexec -U rustmad .* mkdir -p -m 750 /var/db/rustmad-maps/pbf' "$TMP/jexec.log")" "1"
check "fetch_state_dir" "$(grep -c 'state_dir' "$TMP/out")" "0"
check "fetch_secret_not_printed" "$(grep -c mq-secret "$TMP/out")" "0"
# The mesh BBS: no MQTT needed, no fetch; the core gets [mesh] and a token, the BBS jail trusts
# the proxy certificate and reaches the core as rustmad.home.
reset
: > "$TMP/jexec.log"
MESH_NODE_URL=http://10.0.0.5 $I --yes --backend=mock --services=core,mesh --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "mesh_install_exit" "$?" "0"
check "mesh_create_order" "$(grep '^backend_create' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | tr '\n' ' ')" "rustmad-core rustmad-mesh "
check "mesh_provisioned" "$(grep -c '^rustmad-mesh ' "$PROV")" "1"
check "mesh_node_url" "$(grep -c '^http_url = "http://10.0.0.5"$' "$TMP/mesh-seen.toml")" "1"
check "mesh_core_url" "$(grep -c '^url = "https://rustmad.home"$' "$TMP/mesh-seen.toml")" "1"
check "mesh_ca_file" "$(grep -c '^ca_file = "/usr/local/etc/rustmad/home.crt"$' "$TMP/mesh-seen.toml")" "1"
check "mesh_core_token_both_jails" "$(grep -c "mesh-core.token 6[04]0" "$TMP/jexec.log")" "2"
check "mesh_core_section" "$(grep -c 'token_file = "/usr/local/etc/rustmad/mesh-core.token"' "$TMP/jexec.log")" "1"
check "mesh_hosts_line" "$(grep -c 'rustmad.home' "$TMP/jexec.log" | awk '{print ($1 > 0)}')" "1"
check "mesh_started" "$(grep -c 'service rustmad_mesh start' "$TMP/jexec.log")" "1"
# A re-made core has an empty component registry: its components are made again too.
echo rustmad-core >> "$RUSTMAD_STATE_DIR/pending"
MESH_NODE_URL=http://10.0.0.5 $I --yes --backend=mock --services=core,mesh --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "core_remade_exit" "$?" "0"
check "core_remade_components_too" "$(grep '^backend_destroy' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | tr '\n' ' ')" "rustmad-core rustmad-mesh "
check "core_remade_mesh_provisioned" "$(grep -c '^rustmad-mesh ' "$PROV")" "2"
reset
MESH_NODE_URL='http://x" y' $I --yes --backend=mock --services=core,mesh --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "mesh_bad_node_url_exit_2" "$?" "2"
# The graph build limit: 90 % of the jail memory limit (Sylve), none without it.
check "maps_no_graph_limit_without_sylve_memory" "$(grep -c '^graph_memory_gb' "$TMP/maps-seen.toml")" "0"
reset
rm -f "$TMP/maps-seen.toml"
MQTT_PASSWORD=mq-secret SYLVE_MEMORY=2147483648 $I --yes --backend=mock --services=core,maps --provider-url=http://10.9.9.9:11434 --mqtt-host=10.10.0.151 > "$TMP/out" 2>&1
check "maps_graph_limit_from_sylve_memory" "$(grep -c '^graph_memory_gb = 1.8$' "$TMP/maps-seen.toml")" "1"
# OS image: maps without an external broker get the bundled one (jail rustmad-mqtt).
reset
fake jexec 'echo "jexec $*" >> '"$TMP"'/jexec.log
case "$*" in *"pw groupshow"*) exit 1 ;; *"^password_file"*) echo /usr/local/etc/mosquitto/passwd ;; *"^acl_file"*) echo /usr/local/etc/mosquitto/acl ;; esac'
RUSTMAD_IMAGE=1 $I --yes --backend=mock --services=core,maps --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "bundled_mqtt_exit" "$?" "0"
check "bundled_mqtt_first" "$(grep '^backend_create' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | head -1)" "rustmad-mqtt"
check "bundled_mqtt_provisioned" "$(grep -c '^mqtt JAIL=rustmad-mqtt' "$PROV")" "1"
mq=$(grep '^backend_addr rustmad-mqtt' "$RUSTMAD_MOCK_LOG" >/dev/null && cat "$RUSTMAD_MOCK_DIR/addr/rustmad-mqtt")
check "bundled_mqtt_core_host" "$(sed -n '/^\[mqtt\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c "^host = \"$mq\"\$")" "1"
check "bundled_mqtt_maps_host" "$(grep -c "^host = \"$mq\"\$" "$TMP/maps-seen.toml")" "1"
check "bundled_mqtt_account" "$(grep -c 'jexec rustmad-mqtt service mosquitto reload' "$TMP/jexec.log")" "1"
check "bundled_mqtt_password_not_printed" "$(grep -c "$(sed -n 's/^password = "\(.*\)"$/\1/p' "$RUSTMAD_CONFIG" | head -1)" "$TMP/out")" "0"

# OS image: the local LLM is llama.cpp (embeddings 8081, chat 8080).
reset
RUSTMAD_LLM_ENGINE=llamacpp $I --yes --backend=mock --services=core --provider=local > "$TMP/out" 2>&1
check "llamacpp_install_exit" "$?" "0"
check "llamacpp_engine_passed" "$(grep -c '^llm JAIL=.*ENGINE=llamacpp' "$PROV")" "1"
la=$(cat "$RUSTMAD_MOCK_DIR/addr/rustmad-llm")
check "llamacpp_embed_url" "$(sed -n '/^\[provider\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c "^base_url = \"http://$la:8081\"\$")" "1"
check "llamacpp_chat_url" "$(grep -c "^chat_base_url = \"http://$la:8080\"\$" "$RUSTMAD_CONFIG")" "1"
mline="$RUSTMAD_MOCK_DIR/root/rustmad-llm/var/db/rustmad-llm/models $RUSTMAD_MOCK_DIR/root/rustmad-core/var/db/rustmad/models nullfs ro,late 0 0"
check "models_share_journal" "$(grep -cxF "rustmad-llm rustmad-core $mline" "$RUSTMAD_STATE_DIR/shares")" "1"
check "models_dir_in_config" "$(sed -n '/^\[provider\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c '^models_dir = "/var/db/rustmad/models"$')" "1"

# OS image: the assistant jail — config with the core tokens, the proxy name and certificate,
# zeroclaw_url in the core config, then started.
reset
: > "$TMP/jexec.log"
fake jexec 'echo "jexec $*" >> '"$TMP"'/jexec.log
case "$*" in *"pw groupshow"*) exit 1 ;; *"sed -n s/^api_token"*) echo api-secret ;; *"sed -n s/^agent_ops_token"*) echo ops-secret ;; esac'
fake pfctl 'echo "pfctl $*" >> '"$TMP"'/pfctl.log'
RUSTMAD_PF_ANCHOR="$TMP/pf.anchor" RUSTMAD_IMAGE=1 RUSTMAD_LLM_ENGINE=llamacpp $I --yes --backend=mock --services=core,llm,assistant --provider=local > "$TMP/out" 2>&1
check "assistant_install_exit" "$?" "0"
check "assistant_provisioned" "$(grep -c '^zeroclaw JAIL=rustmad-assistant' "$PROV")" "1"
aa=$(cat "$RUSTMAD_MOCK_DIR/addr/rustmad-assistant")
check "assistant_url_in_core" "$(grep -c "zeroclaw_url = \"http://$aa:42617\"" "$TMP/jexec.log")" "1"
check "assistant_config_put" "$(grep -c 'rustmad-assistant .*/home/zeroclaw/.zeroclaw/config.toml' "$TMP/jexec.log")" "1"
check "assistant_hosts" "$(grep -c 'rustmad-assistant sh -c .*rustmad\\.home' "$TMP/jexec.log")" "1"
check "assistant_core_conf_private_tmp" "$(grep 'rustmad-assistant\|zeroclaw_url' "$TMP/jexec.log" | grep -F 'grep -q "^zeroclaw_url' | grep -c 'umask 077.*mktemp')" "1"
check "assistant_pf_anchor" "$(cat "$TMP/pf.anchor" 2>/dev/null | tr '\n' '|')" "pass in quick on mock-rustmad-core inet proto tcp to $aa port 42617|block in quick inet proto tcp to $aa port 42617|"
check "assistant_pf_loaded" "$(grep -c "^pfctl -a rustmad -f $TMP/pf.anchor\$" "$TMP/pfctl.log" 2>/dev/null)" "1"
check "assistant_started" "$(grep -c 'jexec rustmad-assistant service zeroclaw start' "$TMP/jexec.log")" "1"
check "assistant_tokens_not_in_argv" "$(grep -c 'api-secret\|ops-secret' "$TMP/jexec.log")" "0"
check "assistant_tokens_not_printed" "$(grep -c 'api-secret\|ops-secret' "$TMP/out")" "0"

# The models mount is checked after mounting: a misplaced mount is undone, not journaled.
reset
: > "$TMP/mount-misplaced"
RUSTMAD_LLM_ENGINE=llamacpp $I --yes --backend=mock --services=core --provider=local > "$TMP/out" 2>&1
check "models_misplaced_exit" "$?" "0"
check "models_misplaced_not_journaled" "$(cat "$RUSTMAD_STATE_DIR/shares" 2>/dev/null | grep -c 'rustmad-llm/models')" "0"
check "models_misplaced_unmounted" "$(grep -c '^umount /elsewhere$' "$TMP/mount.log")" "1"
check "models_misplaced_gone" "$(grep -c 'rustmad-llm/models' "$TMP/mounted")" "0"
check "models_misplaced_said" "$(grep -c 'models not shared: the mount does not match' "$TMP/out")" "1"
# The misplaced mount cannot be removed: stop, do not go on with a stray mount.
reset
: > "$TMP/mount-misplaced"; : > "$TMP/umount-fails"
RUSTMAD_LLM_ENGINE=llamacpp $I --yes --backend=mock --services=core --provider=local > "$TMP/out" 2>&1
check "models_stray_mount_exit_1" "$?" "1"

# The source changed during the mount: the new entry is found by comparing mount -p before and after.
reset
: > "$TMP/mount-src-swapped"
RUSTMAD_LLM_ENGINE=llamacpp $I --yes --backend=mock --services=core --provider=local > "$TMP/out" 2>&1
check "models_swapped_exit" "$?" "0"
check "models_swapped_unmounted" "$(grep -c '^umount .*/rustmad-core/var/db/rustmad/models$' "$TMP/mount.log")" "1"
check "models_swapped_gone" "$(grep -c '^/swapped ' "$TMP/mounted")" "0"
check "models_swapped_not_journaled" "$(cat "$RUSTMAD_STATE_DIR/shares" 2>/dev/null | grep -c 'rustmad-llm/models')" "0"


# A template that failed leaves a half-made environment: the next run makes it again (first
# boot of the OS image re-runs the installer), it does not reuse it.
reset
kp=$RUSTMAD_DEPLOY/kiwix/freebsd/provision.sh
cp "$kp" "$TMP/kiwix-ok.sh"
printf '#!/bin/sh\necho "kiwix-broken" >> "%s"\nexit 1\n' "$PROV" > "$kp"
$I --yes --backend=mock --index=disk --services=kiwix > /dev/null 2>&1
check "half_made_first_fails" "$?" "1"
cp "$TMP/kiwix-ok.sh" "$kp"
$I --yes --backend=mock --index=disk --services=kiwix > "$TMP/out" 2>&1
check "half_made_rerun_exit" "$?" "0"
check "half_made_destroyed" "$(grep -c '^backend_destroy rustmad-kiwix' "$RUSTMAD_MOCK_LOG")" "1"
check "half_made_provisioned_again" "$(grep -c '^kiwix JAIL=' "$PROV")" "1"
$I --yes --backend=mock --index=disk --services=kiwix > /dev/null 2>&1
check "done_env_reused" "$(grep -c '^backend_destroy rustmad-kiwix' "$RUSTMAD_MOCK_LOG") $(grep -c '^kiwix JAIL=' "$PROV")" "1 1"

finish
