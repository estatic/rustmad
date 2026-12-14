#!/bin/sh
# zeroclaw_config: the ZeroClaw config from agent/zeroclaw.toml (tokens from the environment).
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/zeroclaw.sh"
T=$INSTALLER/../agent/zeroclaw.toml
out=$(ZC_API_TOKEN=api-tok ZC_OPS_TOKEN=ops-tok zeroclaw_config "$T" llamacpp http://10.77.0.60:8080 local)
c() { printf '%s\n' "$out" | grep -c "$1"; }
check "provider_llamacpp_header" "$(c '^\[providers.models.llamacpp.local\]$')" "1"
check "no_ollama_left" "$(c 'ollama.home')" "0"
check "agents_use_llamacpp" "$(c '^model_provider = "llamacpp.local"$')" "$(grep -c '^model_provider = ' "$T")"
check "provider_uri" "$(c '^uri = "http://10.77.0.60:8080"$')" "1"
check "model" "$(c '^model = "local"$')" "1"
check "mcp_header" "$(printf '%s\n' "$out" | grep -A1 '^url = "https://rustmad.home/mcp"' | grep -c '^headers = { Authorization = "Bearer api-tok" }$')" "1"
check "ops_header" "$(printf '%s\n' "$out" | grep -A1 '^url = "https://rustmad.home/mcp/ops"' | grep -c '^headers = { Authorization = "Bearer ops-tok" }$')" "1"
check "gateway_open_inside" "$(printf '%s\n' "$out" | sed -n '/^\[gateway\]/,$p' | grep -c '^require_pairing = false$\|^port = 42617$\|^host = "0.0.0.0"$')" "3"
out=$(ZC_API_TOKEN=a ZC_OPS_TOKEN=o zeroclaw_config "$T" ollama http://10.1.1.1:11434 qwen3:8b)
check "ollama_kept" "$(c '^\[providers.models.ollama.home\]$')" "1"
check "ollama_uri" "$(c '^uri = "http://10.1.1.1:11434"$')" "1"
check "no_tokens_no_config" "$( (zeroclaw_config "$T" ollama http://x m) >/dev/null 2>&1; echo $?)" "1"
finish
