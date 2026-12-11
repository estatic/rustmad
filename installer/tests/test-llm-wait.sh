#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# llm-wait.sh: waits for a .gguf model, then runs llama-server on it.
. "$(dirname "$0")/lib.sh"
W=$INSTALLER/../deploy/llm/freebsd/llm-wait.sh
fake llama-server 'echo "llama-server $*" >> "$TMPDIR/llama.log"'
mkdir -p "$TMP/models"
WAIT_ONCE=1 LLAMA_SERVER=llama-server sh "$W" "$TMP/models" 8081 --embedding > "$TMP/out" 2>&1
check "empty_dir_waits" "$(cat "$TMP/llama.log" 2>/dev/null | grep -c .)" "0"
check "empty_dir_says_so" "$(grep -c 'waiting for a model' "$TMP/out")" "1"
: > "$TMP/models/b.gguf"; : > "$TMP/models/a.gguf"; : > "$TMP/models/notes.txt"
WAIT_ONCE=1 LLAMA_SERVER=llama-server sh "$W" "$TMP/models" 8081 --embedding > "$TMP/out" 2>&1
check "first_model_by_name" "$(cat "$TMP/llama.log")" "llama-server -m $TMP/models/a.gguf --host 0.0.0.0 --port 8081 --embedding"
: > "$TMP/llama.log"
WAIT_ONCE=1 LLAMA_SERVER=llama-server sh "$W" "$TMP/models" 8080 > "$TMP/out" 2>&1
check "chat_no_embedding_flag" "$(cat "$TMP/llama.log")" "llama-server -m $TMP/models/a.gguf --host 0.0.0.0 --port 8080"
check "bad_port_refused" "$( (sh "$W" "$TMP/models" 80x) >/dev/null 2>&1; echo $?)" "2"
finish
