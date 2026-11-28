#!/bin/sh
# Локальный провайдер LLM: нативный ollama (OpenAI-совместимый API, порт 11434).
# LLM_MODELS — модели для загрузки (эмбеддинги и чат).
. "$REPO/deploy/provision-lib.sh"
LLM_MODELS=${LLM_MODELS:-nomic-embed-text qwen3:8b}
pkg_add ollama
# Адрес — через ollama_env (rc.subr); у rc-скрипта своей переменной нет. GPU в джейле нет.
svc_up ollama ollama_use_vulkan=0 ollama_env=OLLAMA_HOST=0.0.0.0:11434
_n=0
until in_jail ollama list >/dev/null 2>&1; do
    _n=$((_n + 1))
    [ "$_n" -lt 30 ] || { echo "provision: ollama не отвечает" >&2; exit 1; }
    sleep 1
done
for _m in $LLM_MODELS; do
    in_jail ollama pull "$_m"
done
