#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# install.sh --services=core,sync on the mock driver: the sync jail, its config and tokens,
# the shares, the peer file, the proxy default server; remove drops the shares.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/deps.sh"

export RUSTMAD_MOCK_DIR="$TMP/mock" RUSTMAD_MOCK_LOG="$TMP/mock.log" \
    RUSTMAD_DEPLOY="$TMP/deploy" RUSTMAD_CONFIG="$TMP/cfg/rustmad.toml" \
    RUSTMAD_FSTAB="$TMP/fstab" PROV="$TMP/prov.log" \
    RUSTMAD_RCD="$TMP/rcd" RUSTMAD_LIBEXEC="$TMP/libexec"
for s in qdrant rustmad-core proxy rustmad-sync rustmad-fetch rustmad-maps mqtt; do
    mkdir -p "$RUSTMAD_DEPLOY/$s/freebsd"
    printf '#!/bin/sh\necho "%s JAIL=$JAIL UID=${RUSTMAD_UID:-}" >> "%s"\n[ -z "${SYNC_TOML:-}" ] || { cp "$SYNC_TOML" "%s"; stat -c %%a "$SYNC_TOML" > "%s"; }\n' \
        "$s" "$PROV" "$TMP/sync-seen.toml" "$TMP/sync-mode" > "$RUSTMAD_DEPLOY/$s/freebsd/provision.sh"
done
fake pkg 'exit 1'
fake service 'exit 1'
fake mount 'if [ "$1" = -p ]; then cat '"$TMP"'/mounted 2>/dev/null; exit 0; fi
echo "mount $*" >> '"$TMP"'/mount.log
[ "$1" = -t ] && echo "$5 $6 nullfs $4 0 0" >> '"$TMP"'/mounted
exit 0'
fake realpath 'echo "$1"'
fake sysrc 'exit 0'
fake umount 'd=$(eval echo "\${$#}"); grep -v " $d " '"$TMP"'/mounted > '"$TMP"'/mounted.new 2>/dev/null; mv '"$TMP"'/mounted.new '"$TMP"'/mounted 2>/dev/null; exit 0'
# jexec: a log of argv; stdin of the files we look at is kept.
fake jexec 'echo "jexec $*" >> '"$TMP"'/jexec.log
case "$*" in
    *default-https.conf*) cat > '"$TMP"'/default-https.seen ;;
    *peer.json*) cat > '"$TMP"'/peer.seen ;;
    *"id -u rustmad"*) echo 1001 ;;
esac
exit 0'
: > "$RUSTMAD_FSTAB"
I="sh $INSTALLER/install.sh"

check "deps_sync_pulls_core" "$(INDEX=disk deps_order sync)" "core sync"

printf '{"name":"home","url":"https://10.0.0.9"}\n' > "$TMP/peer.json"
SYNC_NODE_NAME=laptop $I --yes --backend=mock --index=disk --services=core,sync \
    --provider-url=http://10.9.9.9:11434 --sync-peer-file="$TMP/peer.json" > "$TMP/out" 2>&1
check "sync_install_exit" "$?" "0"
check "sync_create_order" "$(grep '^backend_create' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | tr '\n' ' ')" "rustmad-core rustmad-sync "
check "sync_provisioned" "$(grep -c '^rustmad-sync ' "$PROV")" "1"
T=$TMP/sync-seen.toml
check "sync_config_mode" "$(cat "$TMP/sync-mode")" "600"
check "sync_node_name" "$(grep -c '^node_name = "laptop"$' "$T")" "1"
check "sync_token_file" "$(grep -c '^token_file = "/usr/local/etc/rustmad/sync.token"$' "$T")" "1"
# The core listens on 127.0.0.1 only: sync reaches /ops/sync/ through the proxy gate (8091).
check "sync_core_url" "$(grep -c '^core_url = "http://[0-9.]*:8091"$' "$T")" "1"
check "sync_core_token_file" "$(grep -c '^core_token_file = "/usr/local/etc/rustmad/sync-core.token"$' "$T")" "1"
check "sync_library_kind" "$(grep -c '^dir = "/var/db/rustmad-sync/kinds/library"$' "$T")" "2"
check "sync_no_secret_in_config" "$(grep -Ec '[0-9a-f]{64}' "$T")" "0"
check "ops_token_in_core_jail" "$(grep -c 'sync-ops.token 640 root:rustmad' "$TMP/jexec.log")" "1"
check "ops_token_in_sync_jail" "$(grep -c 'sync-core.token 600 rustmad' "$TMP/jexec.log")" "1"
check "no_token_in_argv" "$(grep -Ec '[0-9a-f]{64}' "$TMP/jexec.log")" "0"
check "no_token_printed" "$(grep -Ec '[0-9a-f]{64}' "$TMP/out")" "0"
check "library_shared" "$(grep -c '/var/db/rustmad-sync/kinds/library nullfs rw' "$RUSTMAD_STATE_DIR/shares")" "1"
check "peer_file_mode" "$(grep -c 'peer.json 600 rustmad' "$TMP/jexec.log")" "1"
check "peer_file_copied" "$(cat "$TMP/peer.seen")" '{"name":"home","url":"https://10.0.0.9"}'
check "proxy_sync_locations" "$(grep -c 'location ^~ /sync/\|location = /.well-known/rustmad' "$TMP/default-https.seen")" "2"
check "proxy_sync_address" "$(grep -c 'proxy_pass http://[0-9.]*:8098;' "$TMP/default-https.seen")" "2"
check "proxy_sync_own_rate" "$(grep -c '^limit_req_zone \$binary_remote_addr zone=sync:1m rate=200r/s;\|limit_req zone=sync burst=400 nodelay;' "$TMP/default-https.seen")" "2"
check "proxy_rest_closed" "$(grep -c 'return 444;' "$TMP/default-https.seen")" "1"
sa=$(grep '^backend_addr rustmad-sync' "$RUSTMAD_MOCK_LOG" >/dev/null && cat "$RUSTMAD_MOCK_DIR/addr/rustmad-sync")
check "proxy_core_gate_listen" "$(grep -c '^    listen 8091;$' "$TMP/default-https.seen")" "1"
check "proxy_core_gate_only_sync" "$(grep -c "allow $sa;" "$TMP/default-https.seen") $(grep -c 'deny all;' "$TMP/default-https.seen")" "1 1"
check "proxy_core_gate_ops_sync" "$(grep -c 'location ^~ /ops/sync/ {' "$TMP/default-https.seen") $(grep -c 'proxy_pass http://127.0.0.1:8090;' "$TMP/default-https.seen")" "1 1"
check "proxy_reloaded" "$(grep -c 'nginx -t' "$TMP/jexec.log")" "1"
check "sync_registered" "$(grep -c 'component sync' "$TMP/out")" "1"
check "sync_started" "$(grep -c 'service rustmad_sync start' "$TMP/jexec.log")" "1"

: > "$TMP/jexec.log"
$I remove sync --yes --confirm=sync --backend=mock > "$TMP/out" 2>&1
check "remove_exit" "$?" "0"
check "remove_drops_shares" "$(grep -c rustmad-sync "$RUSTMAD_STATE_DIR/shares")" "0"
check "remove_closes_proxy" "$(grep -c 'ssl_reject_handshake on;' "$TMP/default-https.seen")" "1"

# A peer file alone adds the sync service (first boot: SERVICES of the answers file).
rm -rf "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_LOG" "$PROV" "$TMP/cfg" "$RUSTMAD_STATE_DIR" "$TMP/mounted"
SYNC_NODE_NAME=laptop $I --yes --backend=mock --index=disk --services=core \
    --provider-url=http://10.9.9.9:11434 --sync-peer-file="$TMP/peer.json" > "$TMP/out" 2>&1
check "peer_file_adds_sync" "$(grep '^backend_create' "$RUSTMAD_MOCK_LOG" | cut -d' ' -f2 | tr '\n' ' ')" "rustmad-core rustmad-sync "

# With maps: a sync-only maps token (not the maps component token), in both jails.
rm -rf "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_LOG" "$PROV" "$TMP/cfg" "$RUSTMAD_STATE_DIR" "$TMP/mounted"
: > "$TMP/jexec.log"
MQTT_PASSWORD=mq-secret SYNC_NODE_NAME=laptop $I --yes --backend=mock --index=disk --services=core,maps,sync \
    --provider-url=http://10.9.9.9:11434 --mqtt-host=10.10.0.151 > "$TMP/out" 2>&1
check "maps_sync_exit" "$?" "0"
check "maps_kind" "$(grep -c '^kind = "maps"$' "$TMP/sync-seen.toml")" "1"
check "maps_token_not_copied" "$(grep -c 'cat /usr/local/etc/rustmad/maps.token' "$TMP/jexec.log")" "0"
check "sync_maps_token_both_jails" "$(grep -c 'sync-maps.token 600 rustmad' "$TMP/jexec.log")" "2"
check "maps_config_gets_sync_token" "$(grep -c 'sync_token_file = "/usr/local/etc/rustmad/sync-maps.token"' "$TMP/jexec.log")" "1"
check "maps_restarted" "$(grep -c 'service rustmad_maps restart' "$TMP/jexec.log")" "1"
check "maps_no_token_in_argv" "$(grep -Ec '[0-9a-f]{64}' "$TMP/jexec.log")" "0"
finish
