#!/bin/sh
# Local LLM provider: native ollama (OpenAI-compatible API, port 11434).
# LLM_MODELS — models to pull (embeddings and chat).
. "$REPO/deploy/provision-lib.sh"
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
