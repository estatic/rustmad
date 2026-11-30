#!/bin/sh
# kiwix-sync: books from the shared rustmad library folder → Kiwix library.xml.
# The rustmad folder is mounted into the Kiwix jail (nullfs, read only). kiwix-serve runs
# with --monitorLibrary and picks up library.xml changes itself.
# The standard kiwix-manage registers books: it writes the full book metadata.
# A book whose file name is already in library.xml (in any folder) is skipped.
# Names are compared after XML decoding: kiwix-manage (pugixml) escapes
# only & < ", and writes ' and > as is.
# A book kiwix-manage did not accept (broken ZIM) is recorded in $KIWIX_SYNC_FAILED
# ("size:mtime name"): one message; a new try when the file changes.
# A book from the shared folder whose file is gone (deleted in rustmad) is removed
# from library.xml. Books from other folders are not touched.
# Run from the Kiwix jail cron once a minute:
#   * * * * * kiwix /usr/local/libexec/kiwix-sync.sh
set -u
lib=${KIWIX_LIBRARY:-/var/db/kiwix/library.xml}
dir=${KIWIX_SHARED:-/var/db/kiwix/shared}
manage=${KIWIX_MANAGE:-kiwix-manage}
failed=${KIWIX_SYNC_FAILED:-/var/db/kiwix/sync-failed}
added=0
removed=0
# The shared folder is not mounted — do not touch library.xml: otherwise all books "vanish".
[ -d "$dir" ] || exit 0
# library.xml attributes are escaped (&amp; and others); file names are not.
xml_unescape() { printf '%s' "$1" | sed -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&quot;/"/g' -e "s/&apos;/'/g" -e "s/&#39;/'/g" -e 's/&amp;/\&/g'; }
work=$(mktemp -d "${TMPDIR:-/tmp}/kiwix-sync.XXXXXX") || exit 1
trap 'rm -rf "$work"' EXIT
pairs=$work/pairs
names=$work/names
: > "$pairs"
: > "$names"
if [ -f "$lib" ]; then
    base=$(dirname "$lib")
    # Pairs "id path" from the entries <book id="…" path="…">; the path is relative to library.xml.
    sed -n 's/.*<book id="\([^"]*\)" path="\([^"]*\)".*/\1 \2/p' "$lib" > "$pairs"
    while read -r id path; do
        path=$(xml_unescape "$path")
        basename "$path" >> "$names"
        case "$path" in /*) abs=$path ;; *) abs=$base/$path ;; esac
        [ "$(dirname "$abs")" = "$dir" ] || continue
        [ -e "$abs" ] && continue
        if "$manage" "$lib" remove "$id"; then
            removed=$((removed + 1))
        else
            echo "kiwix-sync: cannot remove $id ($path)" >&2
        fi
    done < "$pairs"
fi
# File signature: size and modification time. GNU stat -c (tests) first: GNU stat -f gives
# the file system status and does not fail; on FreeBSD -c fails and stat -f works.
sig() { stat -c '%s:%Y' "$1" 2>/dev/null || stat -f '%z:%m' "$1"; }
: > "$work/failed"
for f in "$dir"/*.zim; do
    [ -f "$f" ] || continue
    name=$(basename "$f")
    grep -qxF -- "$name" "$names" && continue
    line="$(sig "$f") $name"
    if [ -f "$failed" ] && grep -qxF -- "$line" "$failed"; then
        echo "$line" >> "$work/failed"
        continue
    fi
    if "$manage" "$lib" add "$f"; then
        added=$((added + 1))
    else
        echo "kiwix-sync: cannot add $f (next try when the file changes)" >&2
        echo "$line" >> "$work/failed"
    fi
done
# Only the failures of this pass: deleted and accepted files leave the list.
cat "$work/failed" > "$failed" 2>/dev/null || echo "kiwix-sync: cannot write $failed" >&2
[ "$removed" -gt 0 ] && echo "kiwix-sync: removed $removed book(s)"
[ "$added" -gt 0 ] && echo "kiwix-sync: added $added book(s)"
exit 0
