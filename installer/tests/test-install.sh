#!/bin/sh
# shellcheck disable=SC2016 # тела поддельных программ — в одинарных кавычках намеренно
# install.sh целиком на драйвере mock: шаблоны поддельные (RUSTMAD_DEPLOY), fstab и mount — в TMP.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"
. "$INSTALLER_LIB/backend/mock.sh"

export RUSTMAD_MOCK_DIR="$TMP/mock" RUSTMAD_MOCK_LOG="$TMP/mock.log" \
    RUSTMAD_DEPLOY="$TMP/deploy" RUSTMAD_CONFIG="$TMP/cfg/rustmad.toml" \
    RUSTMAD_FSTAB="$TMP/fstab" PROV="$TMP/prov.log" \
    RUSTMAD_RCD="$TMP/rcd" RUSTMAD_LIBEXEC="$TMP/libexec"
for s in qdrant llm kiwix sausagewiki rustmad-core proxy; do
    mkdir -p "$RUSTMAD_DEPLOY/$s/freebsd"
    printf '#!/bin/sh\necho "%s JAIL=$JAIL WIKI_ADDR=${WIKI_ADDR:-} KIWIX_ADDR=${KIWIX_ADDR:-} CORE_TOML=${CORE_TOML:-} ZT=${ZEROCLAW_TOKEN:-none}" >> "%s"\n' "$s" "$TMP/prov.log" \
        > "$RUSTMAD_DEPLOY/$s/freebsd/provision.sh"
done
fake pkg 'exit 1'
fake service 'exit 1'
fake mount "echo \"mount \$*\" >> $TMP/mount.log"
fake realpath 'echo "$1"'
fake sysrc "echo \"sysrc \$*\" >> $TMP/sysrc.log"
fake umount "echo \"umount \$*\" >> $TMP/mount.log"
: > "$RUSTMAD_FSTAB"
I="sh $INSTALLER/install.sh"
reset() { /bin/rm -rf "$TMP/mount.log" "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_LOG" "$PROV" "$TMP/cfg" "$RUSTMAD_STATE_DIR"; : > "$RUSTMAD_FSTAB"; }
shares_n() { if [ -f "$RUSTMAD_STATE_DIR/shares" ]; then grep -c nullfs "$RUSTMAD_STATE_DIR/shares"; else echo 0; fi; }
conf() { sed -n "s/^$1 = \"\\(.*\\)\"\$/\\1/p" "$RUSTMAD_CONFIG"; }

$I --yes --backend=mock --services=kiwix,sausagewiki,core --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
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

# Повторная установка ядра (ревью I8): удалить core и поставить снова — токены те же, строка fstab одна.
$I remove core --yes --confirm=core --backend=mock > /dev/null 2>&1
check "remove_core_drops_fstab" "$(shares_n)" "0"
ZEROCLAW_TOKEN=zc-secret $I --yes --backend=mock --services=core --provider-url=http://10.9.9.9:11434 --zeroclaw-url=http://10.0.0.99:42617 > "$TMP/out2" 2>&1
check "rerun_core_provisioned" "$(grep -c '^rustmad-core ' "$PROV")" "2"
check "rerun_keeps_tokens" "$(conf api_token)" "$api"
check "fstab_never_touched" "$(grep -c . "$RUSTMAD_FSTAB")" "0"
check "rerun_fstab_once" "$(shares_n)" "1"
check "zeroclaw_token_in_config" "$(conf zeroclaw_token)" "zc-secret"
check "secret_not_in_template_env" "$(grep -c 'ZT=zc-secret' "$PROV")" "0"
# Ревью I3: среда Kiwix исчезла вне установщика — remove всё равно убирает строку fstab.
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
$I --yes --backend=mock --services=core --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "reuse_existing_not_created" "$(grep -c '^backend_create rustmad-qdrant' "$RUSTMAD_MOCK_LOG")" "0"
check "reuse_existing_not_provisioned" "$(grep -c '^qdrant ' "$PROV")" "0"
check "reuse_existing_url" "$(conf qdrant_url)" "http://$(backend_addr qdrant):6333"
# Ревью C1: чужой (прежний) Kiwix — общую библиотеку не подключать, fstab не трогать.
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
case "$(cat "$TMP/out")" in *"не будет виден в Sylve"*) r=yes ;; *) r=no ;; esac
check "jail_on_sylve_warns" "$r" "yes"
# Ревью I1: путь назначения — ссылка (realpath отличается) — не монтировать.
reset
fake realpath 'echo /etc'
$I --yes --backend=mock --services=kiwix,core --provider-url=http://10.9.9.9:11434 > "$TMP/out" 2>&1
check "symlinked_target_refused" "$(shares_n)" "0"
fake realpath 'case "$1" in */library) echo /root ;; *) echo "$1" ;; esac'
reset
$I --yes --backend=mock --services=kiwix,core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "symlinked_source_refused" "$(shares_n)" "0"
fake realpath 'echo "$1"'
# Ревью M1: адрес среды не IPv4 — отказ.
reset
fake_addr_dir=$RUSTMAD_MOCK_DIR/addr
$I --yes --backend=mock --services=qdrant > /dev/null 2>&1
echo '1.2.3.4;w /etc/x' > "$fake_addr_dir/rustmad-qdrant"
$I --yes --backend=mock --services=core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "bad_addr_refused" "$?" "1"
$I --yes --backend=mock --services= > /dev/null 2>&1
check "empty_selection_exit_2" "$?" "2"
# Компоненты: --mqtt-jail без --mqtt-host — ошибка аргументов; --mqtt-host — раздел [mqtt],
# брокер без --mqtt-jail и без «да» не меняется.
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
# Финальное ревью I6: повторная установка без --mqtt-host сохраняет [mqtt] (хост и пароль).
$I remove core --yes --confirm=core --backend=mock > /dev/null 2>&1
$I --yes --backend=mock --services=core --provider-url=http://10.9.9.9:11434 > /dev/null 2>&1
check "reinstall_rewrote_config" "$(grep -c '^\[provider\]' "$RUSTMAD_CONFIG")" "1"
check "reinstall_keeps_mqtt_host" "$(sed -n '/^\[mqtt\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c '^host = "10.10.0.151"$')" "1"
check "reinstall_keeps_mqtt_password" "$(grep -c '^password = "mq-install-secret"$' "$RUSTMAD_CONFIG")" "1"
$I --frobnicate > /dev/null 2>&1
check "unknown_flag_exit_2" "$?" "2"
finish
