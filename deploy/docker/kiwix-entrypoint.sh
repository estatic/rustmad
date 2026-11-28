#!/bin/sh
# Kiwix for rustmad (Docker and local services on Linux/macOS): adds new ZIM files
# from the core library every 60 s (deploy/kiwix/freebsd/kiwix-sync.sh) and serves them.
# KIWIX_DIR — library.xml folder; KIWIX_SHARED — the core library; KIWIX_SYNC_SCRIPT.
set -u
dir=${KIWIX_DIR:-/kiwix}
mkdir -p "$dir"
lib=$dir/library.xml
[ -f "$lib" ] || printf '<?xml version="1.0" encoding="UTF-8"?>\n<library version="20110515">\n</library>\n' > "$lib"
export KIWIX_LIBRARY=$lib KIWIX_SHARED=${KIWIX_SHARED:-/rustmad-data/library} KIWIX_SYNC_FAILED=$dir/sync-failed
sync=${KIWIX_SYNC_SCRIPT:-/rustmad/kiwix-sync.sh}
( while :; do sh "$sync"; sleep 60; done ) &
exec kiwix-serve --port 8080 --library --monitorLibrary "$lib"
