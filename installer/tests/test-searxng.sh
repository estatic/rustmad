#!/bin/sh
# searxng_settings: SearXNG settings from the package sample — jail address, port, a new key,
# limiter off, the json format added; the rest as in the sample.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/searxng.sh"

sample=$TESTS/fixtures/searxng.yml.sample
f=$TMP/settings.yml
searxng_settings "$sample" 10.10.0.168 8889 > "$f" 2>"$TMP/err"
check "exit_ok" "$?" "0"
check "bind_address" "$(grep -c '^  bind_address: "10.10.0.168"$' "$f")" "1"
check "port" "$(grep -c '^  port: 8889$' "$f")" "1"
check "limiter_off" "$(grep -c '^  limiter: false$' "$f")" "1"
check "json_format" "$(sed -n '/^search:/,/^[a-z]/p' "$f" | grep -c '^    - json$')" "1"
check "html_kept" "$(grep -c '^    - html$' "$f")" "1"
check "keeps_other_keys" "$(grep -c "^default_doi_resolver: 'oadoi.org'$" "$f")" "1"
check "no_default_key" "$(grep -c ultrasecretkey "$f")" "0"
k=$(sed -n 's/^  secret_key: "\(.*\)"$/\1/p' "$f")
check "secret_64_hex" "$(printf '%s' "$k" | grep -Ec '^[0-9a-f]{64}$')" "1"
check "secret_not_printed" "$(grep -c "$k" "$TMP/err")" "0"
k2=$(searxng_settings "$sample" 10.10.0.168 8889 | sed -n 's/^  secret_key: "\(.*\)"$/\1/p')
check "secret_new_each_time" "$([ "$k" != "$k2" ] && echo yes)" "yes"
searxng_settings "$f" 10.10.0.168 8889 > "$TMP/again.yml"
check "json_once_on_rerun" "$(grep -c '^    - json$' "$TMP/again.yml")" "1"
check "bad_addr_exit_2" "$( (searxng_settings "$sample" 'x"y' 8888) >/dev/null 2>&1; echo $?)" "2"
check "bad_port_exit_2" "$( (searxng_settings "$sample" 10.10.0.168 80a) >/dev/null 2>&1; echo $?)" "2"
check "no_sample_exit_2" "$( (searxng_settings "$TMP/none" 10.10.0.168 8888) >/dev/null 2>&1; echo $?)" "2"
finish
