#!/bin/sh
# Qdrant: native package, default config (listens on all addresses, port 6333).
. "$REPO/deploy/provision-lib.sh"
pkg_add qdrant
svc_up qdrant
