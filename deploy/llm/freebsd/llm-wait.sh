#!/bin/sh
# llm-wait.sh <models dir> <port> [--embedding] — wait for a .gguf model in the folder, then
# run llama-server on the first one by name. A model put there later starts the server
# without a reboot (the rc script's daemon -r restarts this script after the server exits).
# Env: LLAMA_SERVER (default /usr/local/bin/llama-server), WAIT_SECS (30), WAIT_ONCE=1 (tests).
set -u
dir=${1:?models dir}
port=${2:?port}
case $port in '' | *[!0-9]*) echo "llm-wait: bad port $port" >&2; exit 2 ;; esac
emb=${3:-}
server=${LLAMA_SERVER:-/usr/local/bin/llama-server}
said=0
while :; do
    model=$(find "$dir" -maxdepth 1 -type f -name '*.gguf' 2>/dev/null | sort | head -n 1)
    if [ -n "$model" ]; then
        # shellcheck disable=SC2086 # $emb is one flag or nothing
        exec "$server" -m "$model" --host 0.0.0.0 --port "$port" $emb
    fi
    [ "$said" = 1 ] || { echo "llm-wait: waiting for a model: put a .gguf file into $dir"; said=1; }
    [ "${WAIT_ONCE:-0}" = 1 ] && exit 0
    sleep "${WAIT_SECS:-30}"
done
