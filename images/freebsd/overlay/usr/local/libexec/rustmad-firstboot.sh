#!/bin/sh
# rustmad-firstboot.sh — the first boot of the rustmad OS image: runs the installer once.
# An answers file on the EFI partition (editable from any computer) → install.sh --answers;
# none → install.sh with dialogs. On failure: the log tail and "Run the installer again?";
# a re-run reuses or replaces half-made jails (the installer default). The marker stops
# later boots from running it again. The console gets RUSTMAD-INSTALL-DONE or
# RUSTMAD-INSTALL-FAILED (the CI smoke test waits for it).
set -u
marker=${RUSTMAD_FIRSTBOOT_MARKER:-/var/db/rustmad-installer/.image-installed}
answers=${RUSTMAD_ANSWERS:-/boot/efi/rustmad-answers}
envf=${RUSTMAD_IMAGE_ENV:-/usr/local/etc/rustmad/image.env}
installer=${RUSTMAD_INSTALLER:-/usr/local/share/rustmad/dist/src/installer/install.sh}
log=${RUSTMAD_FIRSTBOOT_LOG:-/var/log/rustmad-firstboot.log}
console=${RUSTMAD_CONSOLE:-/dev/console}

[ -f "$marker" ] && exit 0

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

while :; do
    if [ -f "$answers" ]; then
        echo "rustmad: installing with the answers file $answers (log: $log)"
        sh "$installer" --answers="$answers" >> "$log" 2>&1
        rc=$?
    else
        sh "$installer"
        rc=$?
    fi
    if [ "$rc" -eq 0 ]; then
        mkdir -p "$(dirname "$marker")"
        : > "$marker"
        say RUSTMAD-INSTALL-DONE
        # CI smoke test only (SMOKE=1 in the answers file): the ops token on the console.
        if [ -f "$answers" ] && tr -d '\r' < "$answers" | grep -qx 'SMOKE=1'; then
            tok=$(sed -n 's/^ops_token = "\([0-9a-f]*\)"$/\1/p' "${RUSTMAD_CONFIG:-/var/db/rustmad-installer/rustmad.toml}" 2>/dev/null)
            [ -z "$tok" ] || say "RUSTMAD-SMOKE-TOKEN=$tok"
        fi
        exit 0
    fi
    echo "rustmad: the installer failed (code $rc)."
    [ -f "$log" ] && tail -n 20 "$log"
    printf 'Run the installer again? [Y/n] '
    # No answer (no terminal, end of input): stop, do not loop.
    read -r ans || ans=n
    case $ans in n | N | no | No) break ;; esac
done
say RUSTMAD-INSTALL-FAILED
exit 1
