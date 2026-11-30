#!/bin/sh
# Backend selection, the mock driver, protection against removing foreign environments.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"

fake pkg 'exit 0'
fake service 'exit 0'
check "select_sylve_when_present" "$(backend_default)" "sylve"
fake pkg 'exit 1'
check "select_jail_when_absent" "$(backend_default)" "jail"
fake pkg 'exit 0'
fake service 'exit 1'
check "sylve_stopped_means_jail" "$(backend_default)" "jail"

fake pkg 'exit 0'
fake service 'exit 0'
backend_select mock
check "flag_wins" "$BACKEND" "mock"

msg=$( (backend_select lxd) 2>&1)
check "unknown_backend_exit_2" "$( (backend_select lxd) 2>/dev/null; echo $?)" "2"
case "$msg" in *"unknown backend: lxd (available: sylve, jail, mock)"*) r=yes ;; *) r="$msg" ;; esac
check "unknown_backend_message" "$r" "yes"

export RUSTMAD_MOCK_DIR="$TMP/mock" RUSTMAD_MOCK_LOG="$TMP/mock.log"
check "env_name" "$(env_name qdrant)" "rustmad-qdrant"
check "env_name_prefix" "$(RUSTMAD_NAME_PREFIX=rustmad-t- env_name qdrant)" "rustmad-t-qdrant"
n=$(env_name qdrant)
check "status_absent" "$(backend_status "$n")" "absent"
backend_create "$n"
check "status_after_create" "$(backend_status "$n")" "stopped"
backend_start "$n"
check "status_after_start" "$(backend_status "$n")" "running"
case "$(backend_addr "$n")" in 10.0.0.*) r=yes ;; *) r=no ;; esac
check "addr" "$r" "yes"
check "list" "$(backend_list)" "$n"
check "jail_name" "$(backend_jail "$n")" "$n"
backend_destroy "$n"
check "status_after_destroy" "$(backend_status "$n")" "absent"
check "mock_log" "$(cut -d' ' -f1 "$RUSTMAD_MOCK_LOG" | tr '\n' ' ')" "backend_create backend_start backend_addr backend_destroy "

check "destroy_refuses_foreign" "$( (backend_destroy qdrant) 2>/dev/null; echo $?)" "3"
mkdir -p "$RUSTMAD_MOCK_DIR"; echo stopped > "$RUSTMAD_MOCK_DIR/rustmad-x"
check "destroy_refuses_unrecorded" "$( (backend_destroy rustmad-x) 2>/dev/null; echo $?)" "3"
check "unrecorded_kept" "$(backend_status rustmad-x)" "stopped"
finish
