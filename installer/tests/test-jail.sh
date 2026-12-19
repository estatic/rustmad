#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# jail driver: ZFS + base.txz + /etc/jail.conf.d + vnet/epair. System programs are fakes.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"

export RUSTMAD_POLL_SECS=0 RUSTMAD_JAIL_MNT="$TMP/mnt" RUSTMAD_JAIL_CONF_DIR="$TMP/jail.conf.d"
CALLS=$TMP/calls
log_fake() { fake "$1" "echo \"$1 \$*\" >> $CALLS; $2"; }
log_fake freebsd-version 'echo 15.1-RELEASE-p2'
log_fake zfs '[ "$1" = list ] && { case "$*" in *zroot/rustmad/*) exit 0 ;; esac; exit 1; }; exit 0'
# fetch: the first call is a network failure (a one-off DNS failure on a live host), then success.
log_fake fetch 'if [ ! -f "$TMPDIR/fetch.once" ]; then : > "$TMPDIR/fetch.once"; exit 1; fi; while [ $# -gt 0 ]; do [ "$1" = -o ] && { mkdir -p "$(dirname "$2")"; echo base > "$2"; }; shift; done'
log_fake tar 'exit 0'
log_fake rmdir 'exit 0'
# sysrc: host values — the file $TMP/hostrc (jail_enable, jail_list); -f — the jail file.
printf 'jail_enable=NO\njail_list=\n' > "$TMP/hostrc"
cat > "$TMP/bin/sysrc" <<SYSRC
#!/bin/sh
echo "sysrc \$*" >> $CALLS
[ "\$1" = -f ] && exit 0
if [ "\$1" = -n ]; then sed -n "s/^\$2=//p" $TMP/hostrc; exit 0; fi
for a; do
    case \$a in
        *+=*) k=\${a%%+=*}; v=\${a#*+=}; old=\$(sed -n "s/^\$k=//p" $TMP/hostrc); new=\$(echo "\$old \$v" | xargs) ;;
        *-=*) k=\${a%%-=*}; v=\${a#*-=}; old=\$(sed -n "s/^\$k=//p" $TMP/hostrc); new=\$(echo " \$old " | sed "s/ \$v / /" | xargs) ;;
        *=*) k=\${a%%=*}; new=\${a#*=} ;;
    esac
    grep -v "^\$k=" $TMP/hostrc > $TMP/hostrc.new; echo "\$k=\$new" >> $TMP/hostrc.new; mv $TMP/hostrc.new $TMP/hostrc
done
SYSRC
chmod +x "$TMP/bin/sysrc"
log_fake service 'exit 0'
log_fake jexec 'exit 0'
log_fake ifconfig 'case "$1" in -l) echo "lo0 em0 epair0a epair50a 8LX1Hkbb" ;; -g) echo 8LX1Hkbb ;; esac'
log_fake jls 'exit 1'
mkdir -p "$TMP/etc"
backend_select jail

backend_create rustmad-qdrant
conf=$RUSTMAD_JAIL_CONF_DIR/rustmad-qdrant.conf
c=$(cat "$conf" 2>/dev/null)
has() { case "$c" in *"$1"*) echo yes ;; *) echo "no: $1" ;; esac; }
check "conf_vnet" "$(has 'vnet;')" "yes"
check "conf_epair_free_unit" "$(has 'vnet.interface = "epair51b";')" "yes"
check "conf_path" "$(has "path = \"$RUSTMAD_JAIL_MNT/qdrant\";")" "yes"
check "conf_bpf_for_dhcp" "$(has "exec.created = \"/sbin/devfs -m $RUSTMAD_JAIL_MNT/qdrant/dev rule apply path bpf* unhide\";")" "yes"
check "conf_rc" "$(has 'exec.start = "/bin/sh /etc/rc";')" "yes"
check "conf_bridge" "$(has 'addm epair51a')" "yes"
check "conf_bridge_name" "$(has '8LX1Hkbb')" "yes"
check "base_matches_host_version" "$(grep -c 'fetch .*15.1-RELEASE/base.txz' "$CALLS")" "2"
check "fetch_retried" "$(grep -c '^fetch ' "$CALLS")" "2"
first_zfs=$(grep -n '^zfs create' "$CALLS" | head -1 | cut -d: -f1)
first_fetch=$(grep -n '^fetch ' "$CALLS" | head -1 | cut -d: -f1)
check "parent_dataset_before_base_cache" "$([ "$first_zfs" -lt "$first_fetch" ] && echo yes || echo no)" "yes"
check "parent_dataset" "$(grep -c "^zfs create -p -o mountpoint=$RUSTMAD_JAIL_MNT zroot/rustmad\$" "$CALLS")" "1"
check "dataset_created" "$(grep -c 'zfs create -p -o mountpoint=.* zroot/rustmad/qdrant' "$CALLS")" "1"
check "jail_list_added" "$(grep -c 'sysrc jail_list+=rustmad-qdrant' "$CALLS")" "1"
check "dhcp_inside" "$(grep -c 'sysrc -f .*/etc/rc.conf ifconfig_epair51b=SYNCDHCP' "$CALLS")" "1"
check "recorded" "$(cat "$RUSTMAD_STATE_DIR/created")" "rustmad-qdrant"
check "status_stopped" "$(backend_status rustmad-qdrant)" "stopped"
check "status_absent" "$(backend_status rustmad-nope)" "absent"

backend_create rustmad-kiwix
check "base_cached" "$(grep -c '^fetch ' "$CALLS")" "2"
check "second_epair_unit" "$(grep -c 'vnet.interface = "epair52b"' "$RUSTMAD_JAIL_CONF_DIR/rustmad-kiwix.conf")" "1"
check "list" "$(backend_list | tr '\n' ' ')" "rustmad-kiwix rustmad-qdrant "

backend_start rustmad-qdrant
check "start_via_service" "$(grep -c 'service jail start rustmad-qdrant' "$CALLS")" "1"
log_fake jls '[ "$2" = rustmad-qdrant ] && exit 0; exit 1'
check "status_running" "$(backend_status rustmad-qdrant)" "running"
log_fake jexec 'printf "lo0: flags=8049<UP>\n\tinet 127.0.0.1 netmask 0xff000000\nepair51b: flags=8863<UP>\n\tinet 10.10.0.77 netmask 0xffffff00\n"'
check "addr" "$(backend_addr rustmad-qdrant)" "10.10.0.77"
check "jail_name" "$(backend_jail rustmad-qdrant)" "rustmad-qdrant"
check "root" "$(backend_root rustmad-qdrant)" "$RUSTMAD_JAIL_MNT/qdrant"

backend_destroy rustmad-qdrant
check "destroy_stops" "$(grep -c 'service jail stop rustmad-qdrant' "$CALLS")" "1"
check "destroy_removes_dataset" "$(grep -c 'zfs destroy -r zroot/rustmad/qdrant' "$CALLS")" "1"
check "destroy_removes_mountpoint_dir" "$(grep -c "^rmdir $RUSTMAD_JAIL_MNT/qdrant" "$CALLS")" "1"
check "destroy_removes_conf" "$([ -f "$conf" ] && echo kept || echo removed)" "removed"
check "destroy_jail_list" "$(grep -c 'sysrc jail_list-=rustmad-qdrant' "$CALLS")" "1"
check "jail_enable_kept_while_one_left" "$(sed -n 's/^jail_enable=//p' "$TMP/hostrc")" "YES"
log_fake jls 'exit 1'
backend_destroy rustmad-kiwix
check "jail_list_empty" "$(sed -n 's/^jail_list=//p' "$TMP/hostrc")" ""
check "jail_enable_restored" "$(sed -n 's/^jail_enable=//p' "$TMP/hostrc")" "NO"
# jail_enable=YES and an empty jail_list (the host starts all jails) — refusal.
printf 'jail_enable=YES\njail_list=\n' > "$TMP/hostrc"
check "refuses_when_all_jails_autostart" "$( (backend_create rustmad-x) >/dev/null 2>&1; echo $?)" "1"
check "refused_kept_rcconf" "$(sed -n 's/^jail_list=//p' "$TMP/hostrc")" ""
check "destroy_refuses_foreign" "$( (backend_destroy qdrant) 2>/dev/null; echo $?)" "3"
check "destroy_never_touches_pool_root" "$(grep -c 'zfs destroy -r zroot/rustmad$' "$CALLS")" "0"
# OS image: a local base.txz — no download at all.
printf 'jail_enable=NO\njail_list=\n' > "$TMP/hostrc"
: > "$CALLS"
echo base > "$TMP/local-base.txz"
(RUSTMAD_BASE_TXZ=$TMP/local-base.txz backend_create rustmad-local) >/dev/null 2>&1
check "base_txz_local_no_fetch" "$(grep -c '^fetch ' "$CALLS")" "0"
check "base_txz_local_unpacked" "$(grep -c "^tar -xf $TMP/local-base.txz -C $RUSTMAD_JAIL_MNT/local" "$CALLS")" "1"
: > "$CALLS"
check "base_txz_missing_dies" "$( (RUSTMAD_BASE_TXZ=$TMP/none.txz backend_create rustmad-none) 2>&1 >/dev/null | grep -c "RUSTMAD_BASE_TXZ $TMP/none.txz is missing")" "1"
check "base_txz_missing_creates_nothing" "$(grep -c '^zfs create' "$CALLS")" "0"
# Just after the jail stops its dataset can be busy for a moment: the destroy is tried again.
printf 'jail_enable=NO\njail_list=\n' > "$TMP/hostrc"
(RUSTMAD_BASE_TXZ=$TMP/local-base.txz backend_create rustmad-busy) >/dev/null 2>&1
: > "$CALLS"; rm -f "$TMPDIR/zfs.busy"
log_fake zfs '[ "$1" = list ] && { case "$*" in *zroot/rustmad/*) exit 0 ;; esac; exit 1; }
if [ "$1" = destroy ]; then n=$(cat "$TMPDIR/zfs.busy" 2>/dev/null || echo 0); echo $((n + 1)) > "$TMPDIR/zfs.busy"; [ "$n" -ge 2 ] || { echo "dataset is busy" >&2; exit 1; }; fi; exit 0'
check "destroy_busy_retried" "$( (backend_destroy rustmad-busy) >/dev/null 2>&1; echo $?) $(grep -c '^zfs destroy -r zroot/rustmad/busy' "$CALLS")" "0 3"
# A dying jail (its TCP connections close slowly) keeps the dataset busy for minutes: the last
# try unmounts it by force.
log_fake zfs '[ "$1" = list ] && { case "$*" in *zroot/rustmad/*) exit 0 ;; esac; exit 1; }
[ "$1 $2 $3" = "destroy -r -f" ] && exit 0; [ "$1" = destroy ] && { echo "dataset is busy" >&2; exit 1; }; exit 0'
(RUSTMAD_BASE_TXZ=$TMP/local-base.txz backend_create rustmad-dying) >/dev/null 2>&1
: > "$CALLS"
check "destroy_dying_forced" "$( (backend_destroy rustmad-dying) >/dev/null 2>&1; echo $?) $(grep -c '^zfs destroy -r -f zroot/rustmad/dying' "$CALLS")" "0 1"

# The same environment name gets the same MAC: a re-made jail keeps its DHCP lease (dnsmasq
# gives rustmad-core 10.77.0.10 only while no other MAC holds that lease).
log_fake zfs '[ "$1" = list ] && { case "$*" in *zroot/rustmad/*) exit 0 ;; esac; exit 1; }; exit 0'
printf 'jail_enable=NO\njail_list=\n' > "$TMP/hostrc"
mac() { sed -n 's/.*ifconfig epair[0-9]*b ether \([0-9a-f:]*\)";$/\1/p' "$RUSTMAD_JAIL_CONF_DIR/$1.conf"; }
(RUSTMAD_BASE_TXZ=$TMP/local-base.txz backend_create rustmad-core) >/dev/null 2>&1
m1=$(mac rustmad-core)
(backend_destroy rustmad-core) >/dev/null 2>&1
(RUSTMAD_BASE_TXZ=$TMP/local-base.txz backend_create rustmad-core) >/dev/null 2>&1
(RUSTMAD_BASE_TXZ=$TMP/local-base.txz backend_create rustmad-llm) >/dev/null 2>&1
check "mac_local_unicast" "$(printf '%s' "$m1" | grep -cE '^02:72:6d(:[0-9a-f]{2}){3}$')" "1"
check "mac_same_name_same" "$(mac rustmad-core)" "$m1"
check "mac_other_name_other" "$([ "$(mac rustmad-llm)" != "$m1" ] && echo yes)" "yes"

finish
