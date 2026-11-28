#!/bin/sh
# Qdrant: нативный пакет, конфиг по умолчанию (слушает все адреса, порт 6333).
. "$REPO/deploy/provision-lib.sh"
pkg_add qdrant
svc_up qdrant
