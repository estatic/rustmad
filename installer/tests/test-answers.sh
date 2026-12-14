#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# install.sh --answers=<file>: KEY=value lines, checked before any jail is made.
. "$(dirname "$0")/lib.sh"
export RUSTMAD_MOCK_DIR="$TMP/mock" RUSTMAD_MOCK_LOG="$TMP/mock.log" \
    RUSTMAD_DEPLOY="$TMP/deploy" RUSTMAD_CONFIG="$TMP/cfg/rustmad.toml" \
    RUSTMAD_FSTAB="$TMP/fstab" RUSTMAD_RCD="$TMP/rcd" RUSTMAD_LIBEXEC="$TMP/libexec"
for s in qdrant llm rustmad-core proxy; do
    mkdir -p "$RUSTMAD_DEPLOY/$s/freebsd"
    printf '#!/bin/sh\necho "%s" >> "%s"\n' "$s" "$TMP/prov.log" > "$RUSTMAD_DEPLOY/$s/freebsd/provision.sh"
done
fake pkg 'exit 1'
fake service 'exit 1'
fake mount 'exit 0'
fake realpath 'echo "$1"'
fake sysrc 'exit 0'
: > "$RUSTMAD_FSTAB"
I="sh $INSTALLER/install.sh"
reset() { /bin/rm -rf "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_LOG" "$TMP/prov.log" "$TMP/cfg" "$RUSTMAD_STATE_DIR"; }
A=$TMP/answers

# Windows line ends (the file is edited on any computer) and comments are fine.
printf '# rustmad answers\r\nLANG=ru\r\nSERVICES=core\r\n\r\nPROVIDER_URL=http://10.9.9.9:11434\r\nINDEX=disk\r\n' > "$A"
# No --yes and no terminal: --answers alone must not ask anything.
$I --backend=mock --answers="$A" < /dev/null > "$TMP/out" 2>&1
check "answers_valid_runs_yes" "$?" "0"
check "answers_lang" "$(sed -n '/^\[ui\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c '^lang = "ru"$')" "1"
check "answers_index" "$(sed -n '/^\[index\]/,/^\[/p' "$RUSTMAD_CONFIG" | grep -c '^backend = "disk"$')" "1"
check "answers_provider" "$(grep -c '^base_url = "http://10.9.9.9:11434"$' "$RUSTMAD_CONFIG")" "1"

reset
printf 'LANG=en\nSERVICES=core\nPASSWORD=x\n' > "$A"
$I --backend=mock --answers="$A" < /dev/null > "$TMP/out" 2>&1
check "answers_unknown_key_exit_2" "$?" "2"
check "answers_unknown_key_dies_before_jails" "$(cat "$RUSTMAD_MOCK_LOG" 2>/dev/null | grep -c '^backend_create')" "0"
check "answers_unknown_key_line" "$(grep -c 'answers line 3: unknown key PASSWORD' "$TMP/out")" "1"

reset
printf 'SERVICES=core,redis\n' > "$A"
$I --backend=mock --answers="$A" < /dev/null > "$TMP/out" 2>&1
check "answers_bad_service_dies" "$?" "2"
check "answers_bad_service_line" "$(grep -c 'answers line 1: unknown service redis' "$TMP/out")" "1"

for bad in 'LANG=xx' 'INDEX=ram' 'PROVIDER_URL=ftp://x' 'MESH_NODE_URL=http://a b' 'SERVICES=' 'LANG' 'LANG=en' ; do
    reset
    if [ "$bad" = LANG=en ]; then printf 'LANG=en\nLANG=ru\n' > "$A"; else printf '%s\n' "$bad" > "$A"; fi
    $I --backend=mock --answers="$A" < /dev/null > /dev/null 2>&1
    check "answers_bad_value_${bad%%=*}_${bad#*=}" "$?" "2"
done
$I --backend=mock --answers="$TMP/none" < /dev/null > /dev/null 2>&1
check "answers_missing_file_exit_2" "$?" "2"
# PROVIDER_URL=local: the local LLM jail.
reset
printf 'SERVICES=core\nPROVIDER_URL=local\n' > "$A"
$I --backend=mock --answers="$A" < /dev/null > /dev/null 2>&1
check "answers_provider_local" "$(grep -c '^llm$' "$TMP/prov.log")" "1"
# SMOKE=1: the CI smoke test key (only the value 1); it changes nothing in the install.
reset
printf 'SERVICES=core\nPROVIDER_URL=local\nSMOKE=1\n' > "$A"
$I --backend=mock --answers="$A" < /dev/null > /dev/null 2>&1
check "answers_smoke_ok" "$?" "0"
reset
printf 'SMOKE=yes\n' > "$A"
$I --backend=mock --answers="$A" < /dev/null > /dev/null 2>&1
check "answers_smoke_bad_value" "$?" "2"
finish
