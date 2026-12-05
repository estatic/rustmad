#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# Choice of the search index (--index=disk|qdrant) and the migration on a change.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"
. "$INSTALLER_LIB/backend/mock.sh"

export RUSTMAD_MOCK_DIR="$TMP/mock" RUSTMAD_MOCK_LOG="$TMP/mock.log" \
    RUSTMAD_DEPLOY="$TMP/deploy" RUSTMAD_CONFIG="$TMP/cfg/rustmad.toml" \
    RUSTMAD_FSTAB="$TMP/fstab" RUSTMAD_RCD="$TMP/rcd" RUSTMAD_LIBEXEC="$TMP/libexec" \
    RUSTMAD_MOCK_EXEC=1
for s in qdrant llm kiwix sausagewiki rustmad-core proxy; do
    mkdir -p "$RUSTMAD_DEPLOY/$s/freebsd"
    printf '#!/bin/sh\necho "%s JAIL=$JAIL" >> "%s"\n' "$s" "$TMP/prov.log" > "$RUSTMAD_DEPLOY/$s/freebsd/provision.sh"
done
fake pkg 'exit 1'
fake service 'exit 1'
fake mount 'exit 0'
fake realpath 'echo "$1"'
fake sysrc 'exit 0'
: > "$RUSTMAD_FSTAB"
I="sh $INSTALLER/install.sh --yes --backend=mock --provider-url=http://10.9.9.9:11434"
LIVE="$RUSTMAD_MOCK_DIR/root/rustmad-core/usr/local/etc/rustmad/rustmad.toml"
reset() { /bin/rm -rf "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_LOG" "$TMP/prov.log" "$TMP/cfg" "$RUSTMAD_STATE_DIR"; }
sec() { sed -n "/^\\[$1\\]\$/,/^\\[/s/^$2 = \"\\(.*\\)\"\$/\\1/p" "${3:-$RUSTMAD_CONFIG}"; }
n() { grep -c "$1" "$2" 2>/dev/null || true; }
# The core template installs the config in the jail: the mock provision does not, so copy it.
install_live() { mkdir -p "$(dirname "$LIVE")" && cp "$RUSTMAD_CONFIG" "$LIVE"; }

# 1. Fresh install, disk: no Qdrant.
$I --index=disk --services=kiwix,core > "$TMP/out" 2>&1
check "disk_exit" "$?" "0"
check "disk_no_qdrant" "$(n '^backend_create rustmad-qdrant' "$RUSTMAD_MOCK_LOG")" "0"
check "disk_conf_backend" "$(sec index backend)" "disk"
check "disk_conf_dir" "$(sec index dir)" "/var/db/rustmad/index"
check "disk_report" "$(n '^index  *disk' "$TMP/out")" "1"
reset

# 2. No --index with --yes on a fresh host: disk. A listed qdrant is created and reported unused.
$I --services=qdrant,core > "$TMP/out" 2>&1
check "default_disk" "$(sec index backend)" "disk"
check "listed_qdrant_created" "$(n '^backend_create rustmad-qdrant' "$RUSTMAD_MOCK_LOG")" "1"
check "qdrant_unused_report" "$(n 'unused (index = disk)' "$TMP/out")" "1"
reset

# 3. Existing core on Qdrant, switch to disk: migration started in the core jail, config untouched.
$I --index=qdrant --services=core > /dev/null 2>&1
check "qdrant_conf_backend" "$(sec index backend)" "qdrant"
install_live
before=$(cksum < "$LIVE")
$I --index=disk --services=core > "$TMP/out" 2>&1
check "switch_exit" "$?" "0"
check "migration_started" "$(n '^backend_exec rustmad-core daemon -o /var/db/rustmad/migrate.log sh -c .*migrate-index --from-qdrant --switch /usr/local/etc/rustmad/rustmad.toml' "$RUSTMAD_MOCK_LOG")" "1"
check "migration_restarts_core" "$(n 'migrate-index --from-qdrant.*&& service rustmad restart' "$RUSTMAD_MOCK_LOG")" "1"
check "live_conf_untouched" "$(cksum < "$LIVE")" "$before"
check "migration_report" "$(n 'migration started' "$TMP/out")" "1"
check "qdrant_kept" "$(n '^backend_destroy' "$RUSTMAD_MOCK_LOG")" "0"
check "live_read_in_jail" "$(n '^backend_exec rustmad-core sh -c \[ -f' "$RUSTMAD_MOCK_LOG")" "1"
# The same backend as the live config (no --index): no new migration.
$I --services=core > /dev/null 2>&1
check "no_second_migration" "$(n 'migrate-index' "$RUSTMAD_MOCK_LOG")" "1"
reset

# 4. Existing core on disk, switch to Qdrant: Qdrant created, live qdrant_url set, --to-qdrant.
$I --index=disk --services=core > /dev/null 2>&1
install_live
$I --index=qdrant --services=core > "$TMP/out" 2>&1
check "to_qdrant_created" "$(n '^backend_create rustmad-qdrant' "$RUSTMAD_MOCK_LOG")" "1"
q=$(backend_addr rustmad-qdrant)
check "to_qdrant_live_url" "$(sed -n 's/^qdrant_url = "\(.*\)"$/\1/p' "$LIVE")" "http://$q:6333"
check "to_qdrant_live_backend_kept" "$(sec index backend "$LIVE")" "disk"
check "to_qdrant_edit_in_jail" "$(n '^backend_exec rustmad-core sh -c sed' "$RUSTMAD_MOCK_LOG")" "1"
check "to_qdrant_migration" "$(n 'migrate-index --to-qdrant --switch' "$RUSTMAD_MOCK_LOG")" "1"
# The disk index is one redb database per process: the core stops for the migration, then starts.
check "to_qdrant_core_stopped" "$(n "sh -c service rustmad stop; su -m rustmad -c 'rustmad-core migrate-index --to-qdrant --switch [^']*'; service rustmad start" "$RUSTMAD_MOCK_LOG")" "1"
reset

$I --index=bogus --services=core > /dev/null 2>&1
check "bad_index_exit_2" "$?" "2"
finish
