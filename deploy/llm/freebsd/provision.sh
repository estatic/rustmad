#!/bin/sh
# Local LLM provider: native ollama (OpenAI-compatible API, port 11434).
# LLM_MODELS — models to pull (embeddings and chat).
. "$REPO/deploy/provision-lib.sh"
# LLM_ENGINE=llamacpp (OS image): llama.cpp chat (8080) and embedding (8081) servers that
# wait for a .gguf model each; nothing is downloaded. Default: ollama with LLM_MODELS.
if [ "${LLM_ENGINE:-ollama}" = llamacpp ]; then
    D=$REPO/deploy/llm/freebsd
    pkg_add llama-cpp
    user_add llm /var/db/rustmad-llm /usr/sbin/nologin
    in_jail install -d -o llm -m 750 /var/db/rustmad-llm /var/db/rustmad-llm/models
    in_jail install -d -o llm -m 750 /var/db/rustmad-llm/models/chat /var/db/rustmad-llm/models/embed
    put /usr/local/libexec/rustmad-llm-wait.sh 755 < "$D/llm-wait.sh"
    put /usr/local/etc/rc.d/rustmad_llm_chat 755 < "$D/rc.d/rustmad_llm_chat"
    put /usr/local/etc/rc.d/rustmad_llm_embed 755 < "$D/rc.d/rustmad_llm_embed"
    svc_up rustmad_llm_chat
    svc_up rustmad_llm_embed
    exit 0
fi
LLM_MODELS=${LLM_MODELS:-nomic-embed-text qwen3:8b}
pkg_add ollama
# The address goes through ollama_env (rc.subr); the rc script has no variable for it. No GPU in the jail.
svc_up ollama ollama_use_vulkan=0 ollama_env=OLLAMA_HOST=0.0.0.0:11434
_n=0
until in_jail ollama list >/dev/null 2>&1; do
    _n=$((_n + 1))
    [ "$_n" -lt 30 ] || { echo "provision: ollama does not answer" >&2; exit 1; }
    sleep 1
done
for _m in $LLM_MODELS; do
    in_jail ollama pull "$_m"
done
