#!/bin/sh
# json_get: the first field by key from JSON on stdin (no jq).
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"

j='{"status":"ok","data":{"token":"eyJ.a\"b","ctId":117,"ok":true}}'
check "string" "$(printf '%s' "$j" | json_get status)" "ok"
check "nested string with escape" "$(printf '%s' "$j" | json_get token)" 'eyJ.a"b'
check "number" "$(printf '%s' "$j" | json_get ctId)" "117"
check "bool" "$(printf '%s' "$j" | json_get ok)" "true"
printf '%s' "$j" | json_get missing >/dev/null
check "missing key exit 1" "$?" "1"
check "first of many" "$(printf '[{"id":1},{"id":2}]' | json_get id)" "1"
check "spaces and newlines" "$(printf '{\n  "name" :\n "rustmad-qdrant"\n}' | json_get name)" "rustmad-qdrant"
finish
