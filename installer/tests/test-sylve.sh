#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# sylve driver: the Sylve HTTP API through a fake curl (fixtures/sylve); jls/jexec are fakes.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/backend.sh"

FAKE_DIR=$TMP/fake
export FAKE_DIR
mkdir -p "$FAKE_DIR"
cp "$TESTS"/fixtures/sylve/*.json "$FAKE_DIR/"
cp "$TESTS/fixtures/sylve/curl" "$TMP/bin/curl"
chmod +x "$TMP/bin/curl"
printf 's3cr3t-pass\n' > "$TMP/pass"
export RUSTMAD_SYLVE_PASS_FILE="$TMP/pass" RUSTMAD_POLL_SECS=0
fake freebsd-version 'echo 15.1-RELEASE-p2'
fake jls 'echo "aaaei /zroot/sylve/jails/112"; echo "aaaez /zroot/sylve/jails/117"'

backend_select sylve

# routes <lines> — a new route table, logs from zero.
routes() {
    printf '%s\n' "$@" > "$FAKE_DIR/routes"
    rm -f "$FAKE_DIR"/curl.req "$FAKE_DIR"/curl.bodies
    sylve_logout
}
reqs() { _n=$(grep -c "^$1\$" "$FAKE_DIR/curl.req" 2>/dev/null); echo "${_n:-0}"; }

routes "POST /auth/login 200 login.json" "GET /utilities/downloads 200 downloads.json" \
    "GET /jail/simple 200 simple.json" "POST /jail 200 created.json"
backend_create rustmad-qdrant
body=$(grep '"ctId"' "$FAKE_DIR/curl.bodies")
case "$body" in *'"name":"rustmad-qdrant"'*'"ctId":117'*) r=yes ;; *) r="$body" ;; esac
check "login_and_create" "$r" "yes"
case "$body" in *'"base":"42f7f8df-dcbc-5ff1-ad93-c45209d733f4"'*) r=yes ;; *) r=no ;; esac
check "base_matches_host_version" "$r" "yes"
check "create_recorded" "$(cat "$RUSTMAD_STATE_DIR/created")" "rustmad-qdrant"
case "$body" in *'"resourceLimits":true,"cores":2,"memory":2147483648'*) r=yes ;; *) r=no ;; esac
check "default_limits" "$r" "yes"
routes "POST /auth/login 200 login.json" "GET /utilities/downloads 200 downloads.json" \
    "GET /jail/simple 200 simple.json" "POST /jail 500 unauth.json"
( SYLVE_LIMITS=false backend_create rustmad-core ) >/dev/null 2>&1
case "$(tail -1 "$FAKE_DIR/curl.bodies")" in *'"resourceLimits":false'*) r=yes ;; *) r=no ;; esac
check "no_limits_for_heavy" "$r" "yes"
check "recorded_before_create_failure" "$(grep -c '^rustmad-core$' "$RUSTMAD_STATE_DIR/created")" "1"

# Sylve 0.3.1: the old paths (/jail/action/…, /jail/state/…) serve the UI page with code 200.
# An answer that is not JSON is an error at once, not a useless wait for ACTIVE.
routes "POST /auth/login 200 login.json" "GET /jail/simple 200 simple-117-off.json" \
    "POST /jail/117/actions/start 200 spa.html"
msg=$( (backend_start rustmad-qdrant) 2>&1); rc=$?
case "$msg" in *"not JSON"*) r=yes ;; *) r="$msg" ;; esac
check "html_200_is_error" "$r" "yes"
check "html_200_exit_code" "$rc" "1"
check "html_200_no_state_polling" "$(reqs 'GET /jail/117/state')" "0"

# Leftovers of a removed jail with the same CTID (Sylve 409 stale artifacts) — the next CTID.
routes "POST /auth/login 200 login.json" "GET /utilities/downloads 200 downloads.json" \
    "GET /jail/simple 200 simple.json" "POST /jail 409 stale.json once" "POST /jail 200 created.json"
backend_create rustmad-llm
check "stale_ctid_skipped" "$(grep -o '"ctId":[0-9]*' "$FAKE_DIR/curl.bodies" | tr '\n' ' ')" '"ctId":117 "ctId":118 '
routes "POST /auth/login 200 login.json" "GET /utilities/downloads 200 downloads.json" \
    "GET /jail/simple 200 simple.json" "POST /jail 409 stale.json"
check "stale_ctid_gives_up" "$( (backend_create rustmad-x) >/dev/null 2>&1; echo $?)" "1"

routes "POST /auth/login 200 login.json" "GET /utilities/downloads 200 downloads-150.json" \
    "GET /jail/simple 200 simple.json"
msg=$( (backend_create rustmad-kiwix) 2>&1)
case "$msg" in *"15.1-RELEASE"*) r=yes ;; *) r="$msg" ;; esac
check "no_matching_base_is_clear_error" "$r" "yes"

routes "POST /auth/login 200 login.json" "GET /jail/simple 200 simple-117-off.json" \
    "POST /jail/117/actions/start 202 queued.json" \
    "GET /jail/117/state 200 state-off.json once" "GET /jail/117/state 200 state-on.json"
backend_start rustmad-qdrant
check "start_waits_active" "$(reqs 'GET /jail/117/state')" "2"
check "status_stopped" "$(backend_status rustmad-qdrant)" "stopped"
check "status_absent" "$(backend_status rustmad-nope)" "absent"

routes "POST /auth/login 200 login.json" "GET /jail/simple 401 unauth.json once" \
    "GET /jail/simple 200 simple-117-on.json"
check "relogin_on_401" "$(backend_status rustmad-qdrant)" "running"
check "relogin_logged_in_twice" "$(reqs 'POST /auth/login')" "2"
routes "POST /auth/login 200 login.json" "GET /jail/simple 401 unauth.json"
check "second_401_fails" "$( (backend_status rustmad-qdrant) >/dev/null 2>&1; echo $?)" "1"

routes "POST /auth/login 200 login.json" "GET /jail/simple 200 simple-117-on.json"
fake jexec 'printf "lo0: flags=8049<UP>\n\tinet 127.0.0.1 netmask 0xff000000\naaaez_net20b: flags=8863<UP>\n\tinet 10.10.0.90 netmask 0xffffff00\n"'
check "addr_from_dhcp_iface" "$(backend_addr rustmad-qdrant)" "10.10.0.90"
check "jail_name_from_jls" "$(backend_jail rustmad-qdrant)" "aaaez"
check "root_from_jls" "$(backend_root rustmad-qdrant)" "/zroot/sylve/jails/117"
fake jexec 'printf "lo0: flags=8049<UP>\n\tinet 127.0.0.1 netmask 0xff000000\naaaez_net20b: flags=8863<UP>\n"'
msg=$( (RUSTMAD_WAIT_SECS=1 backend_addr rustmad-qdrant) 2>&1)
case "$msg" in *"rustmad-qdrant"*) r=yes ;; *) r="$msg" ;; esac
check "addr_timeout" "$r" "yes"

routes "POST /auth/login 200 login.json" "GET /jail/simple 200 simple-117-on.json once" \
    "POST /jail/117/actions/stop 202 queued.json" "GET /jail/117/state 200 state-off.json" \
    "GET /jail/simple 200 simple-117-off.json" \
    "DELETE /jail/117?deletemacs=true&deleterootfs=true 200 deleted.json"
# Host: Sylve leaves the epair of a removed jail on the bridge — the driver removes it by its description.
fake ifconfig 'case "$1" in -l) echo "em0 aaaez_net20a aaaez_net20b aaaei_net15a" ;; aaaez_net20a) [ "${2:-}" = destroy ] && echo "destroy $1" >> "$FAKE_DIR/ifc"; echo "description: (rustmad-qdrant) (117)" ;; aaaei_net15a) echo "description: (qdrant) (112)" ;; *) echo "" ;; esac'
backend_destroy rustmad-qdrant
check "destroy_removes_leftover_epair" "$(cat "$FAKE_DIR/ifc" 2>/dev/null)" "destroy aaaez_net20a"
check "destroy_calls_delete_with_both_flags" "$(reqs 'DELETE /jail/117?deletemacs=true&deleterootfs=true')" "1"
check "destroy_forgets" "$(grep -c "^rustmad-qdrant$" "$RUSTMAD_STATE_DIR/created")" "0"
check "destroy_refuses_foreign" "$( (backend_destroy qdrant) 2>/dev/null; echo $?)" "3"

# Live check: a stop right after a start — 409 lifecycle_task_in_progress. Wait and retry.
routes "POST /auth/login 200 login.json" "GET /jail/simple 200 simple-117-on.json" \
    "POST /jail/117/actions/stop 409 busy.json once" "POST /jail/117/actions/stop 202 queued.json" \
    "GET /jail/117/state 200 state-off.json"
backend_stop rustmad-qdrant
check "retry_while_lifecycle_task" "$(reqs 'POST /jail/117/actions/stop')" "2"
routes "POST /auth/login 200 login.json" "GET /jail/simple 200 simple-117-on.json" \
    "POST /jail/117/actions/stop 409 busy.json"
check "lifecycle_wait_limited" "$( (RUSTMAD_WAIT_SECS=2 backend_stop rustmad-qdrant) >/dev/null 2>&1; echo $?)" "1"

grep -q 's3cr3t-pass\|tok-XYZ' "$FAKE_DIR/curl.argv"
check "secrets_not_in_argv" "$?" "1"
sylve_logout
finish
