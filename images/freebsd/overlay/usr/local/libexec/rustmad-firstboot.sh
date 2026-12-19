#!/bin/sh
# rustmad-firstboot.sh — the first boot of the rustmad OS image: runs the installer once.
# An answers file on the EFI partition (editable from any computer) → install.sh --answers;
# none → install.sh with dialogs. On failure with dialogs: the log tail and "Run the installer
# again?" (with the answers file: FAILED, the next boot runs it again);
# a re-run reuses or replaces half-made jails (the installer default). The marker stops
# later boots from running it again. Before the install: the home node (lib/sync_ui.sh: find,
# pair, choose); after it, the first migration (a failed one does not fail the install).
# The console gets RUSTMAD-INSTALL-DONE or
# RUSTMAD-INSTALL-FAILED (the CI smoke test waits for it).
set -u
marker=${RUSTMAD_FIRSTBOOT_MARKER:-/var/db/rustmad-installer/.image-installed}
answers=${RUSTMAD_ANSWERS:-/boot/efi/rustmad-answers}
envf=${RUSTMAD_IMAGE_ENV:-/usr/local/etc/rustmad/image.env}
installer=${RUSTMAD_INSTALLER:-/usr/local/share/rustmad/dist/src/installer/install.sh}
log=${RUSTMAD_FIRSTBOOT_LOG:-/var/log/rustmad-firstboot.log}
console=${RUSTMAD_CONSOLE:-/dev/console}
sync_ui=${RUSTMAD_SYNC_UI:-/usr/local/share/rustmad/dist/src/installer/lib/sync_ui.sh}

[ -f "$marker" ] && exit 0

# rc(8) gives PATH=/sbin:/bin:/usr/sbin:/usr/bin; the installer, jexec and the pkg scripts in
# the jails need the packages too (mosquitto_passwd, indexinfo).
case ":$PATH:" in *:/usr/local/bin:*) ;; *) PATH=$PATH:/usr/local/sbin:/usr/local/bin ;; esac
export PATH

# The image env: RUSTMAD_* settings only, no secrets.
if [ -f "$envf" ]; then
    while IFS= read -r _l || [ -n "$_l" ]; do
        case $_l in
            RUSTMAD_[A-Z_]*=*)
                _k=${_l%%=*}
                case $_k in *[!A-Z_]*) continue ;; esac
                export "$_k=${_l#*=}"
                ;;
        esac
    done < "$envf"
fi

say() { echo "$1"; echo "$1" >> "$console" 2>/dev/null; }
# copy_new — the bytes of $log after $off to $console; $off moves to the end of what was copied.
copy_new() {
    _n=$(wc -c < "$log")
    [ "$_n" -gt "$off" ] || return 0
    tail -c +$((off + 1)) "$log" | head -c $((_n - off)) >> "$console" 2>/dev/null
    off=$_n
}

# Every machine of the image is named freebsd, and pairing refuses two nodes with one name:
# a name of its own (rustmad-<6 hex>), kept in rc.conf. A name the owner gave stays.
case $(hostname -s 2>/dev/null) in
    "" | freebsd)
        _hn=rustmad-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')
        hostname "$_hn" && sysrc hostname="$_hn" >/dev/null
        say "rustmad: the host name is $_hn"
        ;;
esac

# The home node (node sync): before the installer, once.
SYNC_PEER_FILE=""
if [ -f "$sync_ui" ]; then
    RUSTMAD_CONSOLE=$console
    export RUSTMAD_CONSOLE
    # shellcheck source=/dev/null # the installer of the image
    . "$(dirname "$sync_ui")/common.sh"
    # shellcheck source=/dev/null
    . "$sync_ui"
    if [ -f "$answers" ]; then
        # Unattended: the messages go to the console too (the serial line in CI).
        _so=$(mktemp)
        sync_answers "$answers" > "$_so" 2>&1
        while IFS= read -r _l; do say "$_l"; done < "$_so"
        rm -f "$_so"
    else
        sync_screens
    fi
fi
set --
[ -z "$SYNC_PEER_FILE" ] || set -- "--sync-peer-file=$SYNC_PEER_FILE"

while :; do
    if [ -f "$answers" ]; then
        say "rustmad: installing with the answers file $answers (log: $log)"
        # The output goes to the log and to the console (the serial line in CI): a stuck
        # install shows where it stands. No pipe: a service the installer starts may keep
        # its stdout, and a pipe reader would wait for it for ever. The new bytes of the log
        # go to the console each second and once more after the installer ends: no line is
        # lost on a slow machine (tail -f could start after the first lines).
        : >> "$log"
        off=$(wc -c < "$log")
        sh "$installer" --answers="$answers" "$@" >> "$log" 2>&1 < /dev/null &
        ip=$!
        while kill -0 "$ip" 2>/dev/null; do
            copy_new
            sleep 1
        done
        wait "$ip"
        rc=$?
        copy_new
    else
        sh "$installer" "$@"
        rc=$?
    fi
    if [ "$rc" -eq 0 ]; then
        mkdir -p "$(dirname "$marker")"
        : > "$marker"
        smoke=0
        [ -f "$answers" ] && tr -d '\r' < "$answers" | grep -qx 'SMOKE=1' && smoke=1
        # CI smoke test only: rustmad-smoke/ next to the answers file fills the jails (a
        # book and a model for the migration test).
        if [ "$smoke" = 1 ]; then
            sd=$(dirname "$answers")/rustmad-smoke
            for f in "$sd"/library/*; do
                [ -f "$f" ] || continue
                # shellcheck disable=SC2016,SC2094 # the jail shell expands $1; host file in, jail file out
                jexec rustmad-core sh -c 'cat > "$1" && chown rustmad "$1"' _ "/var/db/rustmad/library/$(basename "$f")" < "$f"
            done
            for f in "$sd"/models/chat/*; do
                [ -f "$f" ] || continue
                # shellcheck disable=SC2016,SC2094
                jexec rustmad-llm sh -c 'mkdir -p "${1%/*}" && cat > "$1"' _ "/var/db/rustmad-llm/models/chat/$(basename "$f")" < "$f"
            done
        fi
        if [ -n "$SYNC_PEER_FILE" ]; then
            # The run output goes to the console (sync_migrate); its last word through say.
            _so=$(mktemp)
            sync_migrate > "$_so" 2>&1
            while IFS= read -r _l; do say "$_l"; done < "$_so"
            rm -f "$_so"
        fi
        say RUSTMAD-INSTALL-DONE
        # CI smoke test only (SMOKE=1 in the answers file): the ops token on the console.
        if [ "$smoke" = 1 ]; then
            tok=$(sed -n 's/^ops_token = "\([0-9a-f]*\)"$/\1/p' "${RUSTMAD_CONFIG:-/var/db/rustmad-installer/rustmad.toml}" 2>/dev/null)
            [ -z "$tok" ] || say "RUSTMAD-SMOKE-TOKEN=$tok"
        fi
        exit 0
    fi
    say "rustmad: the installer failed (code $rc)."
    # Answers file: nobody is at the terminal and the output is already on the console. Ask
    # nothing; the next boot runs the installer again (no marker).
    if [ -f "$answers" ]; then
        say "rustmad: the log is $log; fix the answers file or the cause and reboot."
        break
    fi
    [ -f "$log" ] && tail -n 20 "$log"
    printf 'Run the installer again? [Y/n] '
    # No answer (no terminal, end of input): stop, do not loop.
    read -r ans || ans=n
    case $ans in n | N | no | No) break ;; esac
done
say RUSTMAD-INSTALL-FAILED
exit 1
