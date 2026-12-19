#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# First-boot node migration (lib/sync_ui.sh through rustmad-firstboot.sh): find, pair,
# choose, disk and GPU warnings, mesh help, then the install and the migration.
. "$(dirname "$0")/lib.sh"
FB=$INSTALLER/../images/freebsd/overlay/usr/local/libexec/rustmad-firstboot.sh
T=$TMP
# bsddialog: logs its arguments; answers from the queue $T/q ("<rc> <output>" or "-" per
# call), else the default (Enter): menu → --default-item or the first tag, checklist → the
# "on" tags, inputbox → the initial text. The answer goes to stderr, as bsddialog does.
fake bsddialog '
echo "bsddialog $*" >> '"$T"'/calls
case "$*" in *--infobox*) exit 0 ;; esac
q='"$T"'/q
line=""
if [ -s "$q" ]; then line=$(head -n 1 "$q"); sed -i 1d "$q"; fi
if [ -n "$line" ] && [ "$line" != - ]; then rc=${line%% *}; out=${line#* }; [ "$out" = "$line" ] && out=""; printf "%s" "$out" >&2; exit "$rc"; fi
def=""; type=""
while [ $# -gt 0 ]; do
    case $1 in
        --default-item) def=$2; shift 2; continue ;;
        --title | --yes-label | --no-label | --ok-label | --cancel-label | --extra-label) shift 2; continue ;;
        --menu | --checklist | --inputbox | --yesno | --msgbox) type=$1; shift; text=$1; shift; break ;;
        *) shift ;;
    esac
done
case $type in
    --menu) shift 3; [ -n "$def" ] && printf "%s" "$def" >&2 || printf "%s" "$1" >&2 ;;
    --checklist) shift 3; sel=""; while [ $# -ge 3 ]; do [ "$3" = on ] && sel="$sel${sel:+ }$1"; shift 3; done; printf "%s" "$sel" >&2 ;;
    --inputbox) shift 2; printf "%s" "${1:-}" >&2 ;;
esac
exit 0'
# rustmad-sync on the host: answers from files.
fake rustmad-sync '
echo "rustmad-sync $*" >> '"$T"'/calls
case $1 in
    discover) [ -s '"$T"'/found ] || exit 3; cat '"$T"'/found ;;
    check) rc=$(cat '"$T"'/check-rc 2>/dev/null || echo 0); [ "$rc" = 0 ] && echo "{\"url\":\"https://$2\",\"name\":\"home\"}"; exit "$rc" ;;
    pair) rc=0; if [ -s '"$T"'/pair-rc ]; then rc=$(head -n 1 '"$T"'/pair-rc); sed -i 1d '"$T"'/pair-rc; fi
        [ "$rc" = 0 ] || { echo "https://$2: no answer" >&2; exit "$rc"; }
        while [ $# -gt 0 ]; do [ "$1" = --out ] && echo "{\"name\":\"home\"}" > "$2"; shift; done ;;
    plan) cat '"$T"'/plan ;;
esac'
fake jexec 'echo "jexec $*" >> '"$T"'/calls; echo "books: 10 %" >&2; [ -f '"$T"'/run-report ] && cat '"$T"'/run-report; exit $(cat '"$T"'/run-rc 2>/dev/null || echo 0)'
fake zfs 'cat '"$T"'/avail'
fake pciconf 'cat '"$T"'/pci 2>/dev/null'
fake sysctl 'echo 17179869184'
fake hostname 'echo laptop'
cat > "$T/install.sh" <<F
#!/bin/sh
echo "install \$*" >> "$T/calls"
exit 0
F
GIB=1073741824
NVIDIA="vgapci0@pci0:1:0:0: class=0x030000 rev=0xa1 hdr=0x00 vendor=0x10de device=0x2504
    vendor     = 'NVIDIA Corporation'
    device     = 'GA106 [GeForce RTX 3060]'
    class      = display
    subclass   = VGA"
INTEL_IGPU="vgapci0@pci0:0:2:0: class=0x030000 rev=0x0c hdr=0x00 vendor=0x8086 device=0x46a6
    vendor     = 'Intel Corporation'
    device     = 'Alder Lake-P GT2 [Iris Xe Graphics]'
    class      = display
    subclass   = VGA"
reset() {
    rm -rf "$T/run-report" "$T/calls" "$T/q" "$T/found" "$T/check-rc" "$T/pair-rc" "$T/run-rc" "$T/state" "$T/console" "$T/answers" "$T/sync"
    printf '{"url":"https://192.0.2.9","name":"home","version":"1","sync":1}\n' > "$T/found"
    printf 'kind\tbooks\t%s\t2\nkind\tmodels\t%s\t1\nmodel\tchat\t%s\tchat/qwen-3b.gguf\nkind\twiki\t0\t5\n' \
        $((2 * GIB)) $((2 * GIB)) $((2 * GIB)) > "$T/plan"
    echo $((100 * GIB)) > "$T/avail"
    echo "$NVIDIA" > "$T/pci"
}
fb() {
    RUSTMAD_FIRSTBOOT_MARKER="$T/state/.done" RUSTMAD_ANSWERS="$T/answers" RUSTMAD_IMAGE_ENV="$T/none" \
        RUSTMAD_INSTALLER="$T/install.sh" RUSTMAD_FIRSTBOOT_LOG="$T/fb.log" RUSTMAD_CONSOLE="$T/console" \
        RUSTMAD_SYNC_UI="$INSTALLER_LIB/sync_ui.sh" RUSTMAD_SYNC_BIN=rustmad-sync RUSTMAD_SYNC_STATE="$T/sync" \
        RUSTMAD_SYNC_SELF_URL=https://192.0.2.50 RUSTMAD_POOL=zroot sh "$FB" < /dev/null > "$T/out" 2>&1
}
calls() { grep -c "$1" "$T/calls" 2>/dev/null; }

# Enter only (the pair code typed): found one, paired, all kinds, the migration of all.
reset; printf -- '-\n-\n0 ABCD-2345\n' > "$T/q"
fb
check "enter_exit" "$?" "0"
check "enter_paired" "$(calls 'rustmad-sync pair https://192.0.2.9 ABCD-2345 --out ')" "1"
check "enter_pair_name" "$(calls 'pair .* --name laptop --self-url https://192.0.2.50')" "1"
check "enter_install_with_peer" "$(calls "^install --sync-peer-file=$T/sync/peer.json")" "1"
check "enter_peer_file_mode" "$(stat -c %a "$T/sync/peer.json" 2>/dev/null)" "600"
check "enter_migration_all" "$(grep '^jexec' "$T/calls")" "jexec -U rustmad rustmad-sync rustmad-sync run --config /usr/local/etc/rustmad/sync.toml --first"
check "plan_wait_shown" "$(grep -c -- "--infobox.*hashes its files" "$T/calls")" "1"
check "enter_mesh_help" "$(calls 'msgbox .*Meshtastic')" "1"
check "enter_done" "$(grep -c '^RUSTMAD-INSTALL-DONE$' "$T/console")" "1"
check "enter_no_gpu_warning" "$(calls 'without a graphics card')" "0"

# No: rustmad-sync is never called; the normal install.
reset; printf '0 no\n' > "$T/q"
fb
check "no_exit" "$?" "0"
check "no_sync_calls" "$(calls '^rustmad-sync')" "0"
check "no_install_plain" "$(grep '^install' "$T/calls")" "install "

# None found → Skip → the normal install.
reset; : > "$T/found"; printf -- '-\n0 skip\n' > "$T/q"
fb
check "none_retry_menu" "$(calls 'menu No rustmad node found')" "1"
check "none_skip_no_pair" "$(calls 'rustmad-sync pair')" "0"
check "none_install_plain" "$(grep '^install' "$T/calls")" "install "

# A given IP that is not rustmad → message, then Skip.
reset; printf '0 ip\n0 192.0.2.77\n-\n0 skip\n' > "$T/q"; echo 3 > "$T/check-rc"
fb
check "ip_checked" "$(calls 'rustmad-sync check 192.0.2.77')" "1"
check "ip_not_rustmad_message" "$(calls 'No rustmad node at 192.0.2.77')" "1"

# A wrong code → asked again.
reset; printf -- '-\n-\n0 WRONG\n-\n0 ABCD-2345\n' > "$T/q"; echo 5 > "$T/pair-rc"
fb
check "wrong_code_again" "$(calls 'rustmad-sync pair')" "2"
check "wrong_code_message" "$(calls 'Wrong code')" "1"

# The pair fails (no answer): the message tells how to pair later (the UI cannot).
reset; printf -- '-\n-\n0 ABCD-2345\n-\n' > "$T/q"; echo 3 > "$T/pair-rc"
fb
check "pair_failed_tells_the_command" "$(calls 'Pairing failed.*rustmad-sync pair')" "1"
check "pair_failed_no_settings_hint" "$(calls 'pair later in Settings')" "0"

# The disk is too small: "Choose less" is the default; it goes back to the checklist.
reset; echo $((3 * GIB)) > "$T/avail"; printf -- '-\n-\n0 ABCD-2345\n-\n0\n-\n1\n' > "$T/q"
fb
check "disk_warning_labels" "$(calls 'yes-label Choose less --no-label Go on anyway --yesno')" "2"
check "disk_choose_less_is_default" "$(grep 'Choose less' "$T/calls" | grep -c 'default-no')" "0"
check "disk_back_to_checklist" "$(calls 'checklist')" "2"

# No GPU and a 7 GiB chat model: a warning naming the model; the box stays on.
reset; echo "$INTEL_IGPU" > "$T/pci"
printf 'kind\tmodels\t%s\t1\nmodel\tchat\t%s\tchat/qwen-7b.gguf\n' $((7 * GIB)) $((7 * GIB)) > "$T/plan"
printf -- '-\n-\n0 ABCD-2345\n' > "$T/q"
fb
check "gpu_warning" "$(calls 'msgbox .*chat/qwen-7b.gguf.*without a graphics card')" "1"
check "gpu_model_kept" "$(grep '^jexec' "$T/calls")" "jexec -U rustmad rustmad-sync rustmad-sync run --config /usr/local/etc/rustmad/sync.toml --first"

# Some kinds chosen: only they are migrated.
reset; printf -- '-\n-\n0 ABCD-2345\n0 books wiki\n' > "$T/q"
fb
check "some_kinds" "$(grep '^jexec' "$T/calls")" "jexec -U rustmad rustmad-sync rustmad-sync run --config /usr/local/etc/rustmad/sync.toml --first --kinds books,wiki"

# The answers file: no dialog at all.
reset; printf 'LANG=en\nSYNC_PEER=192.0.2.9\nSYNC_CODE=ABCD-2345\nSYNC_KINDS=books,maps\nSYNC_MESH_HELP=0\n' > "$T/answers"
fb
check "answers_exit" "$?" "0"
check "answers_no_dialog" "$(calls bsddialog)" "0"
check "answers_paired" "$(calls 'rustmad-sync pair 192.0.2.9 ABCD-2345')" "1"
check "answers_install" "$(calls "^install --answers=$T/answers --sync-peer-file=$T/sync/peer.json")" "1"
check "answers_kinds" "$(grep '^jexec' "$T/calls")" "jexec -U rustmad rustmad-sync rustmad-sync run --config /usr/local/etc/rustmad/sync.toml --first --kinds books,maps"

# Unattended (answers file): the pairing result is on the console (the serial line), with the reason.
reset; printf 'LANG=en\nSYNC_PEER=192.0.2.9\nSYNC_CODE=ABCD-2345\n' > "$T/answers"; echo 3 > "$T/pair-rc"
fb
check "answers_pair_failed_console" "$(grep -c 'pairing with 192.0.2.9 failed: https://192.0.2.9: no answer' "$T/console")" "1"
check "answers_pair_failed_installs" "$(grep '^install' "$T/calls")" "install --answers=$T/answers"
# A failed migration: the message is on the console too.
reset; printf 'LANG=en\nSYNC_PEER=192.0.2.9\nSYNC_CODE=ABCD-2345\n' > "$T/answers"; echo 1 > "$T/run-rc"
fb
check "answers_migration_stopped_console" "$(grep -c 'Migration stopped' "$T/console")" "1"
# The reason is the error of the run report (JSON on stdout), not a line of its brackets.
reset; printf 'LANG=en\nSYNC_PEER=192.0.2.9\nSYNC_CODE=ABCD-2345\n' > "$T/answers"; echo 1 > "$T/run-rc"
printf '{\n  "kinds": [\n    {\n      "kind": "books",\n      "copied": 1\n    }\n  ],\n  "error": "index: peer: HTTP 502 Bad Gateway"\n}\n' > "$T/run-report"
fb
check "migration_stopped_reason" "$(grep -c 'Migration stopped: index: peer: HTTP 502 Bad Gateway;' "$T/console")" "1"

# SYNC_PEER=auto at first boot: no search, no pairing, the normal install.
reset; printf 'LANG=en\nSYNC_PEER=auto\nSYNC_CODE=ABCD-2345\n' > "$T/answers"
fb
check "answers_auto_no_discover" "$(calls 'rustmad-sync')" "0"
check "answers_auto_install_plain" "$(grep '^install' "$T/calls")" "install --answers=$T/answers"

# A failed migration does not fail the install.
reset; printf -- '-\n-\n0 ABCD-2345\n' > "$T/q"; echo 1 > "$T/run-rc"
fb
check "failed_migration_exit" "$?" "0"
check "failed_migration_done" "$(grep -c '^RUSTMAD-INSTALL-DONE$' "$T/console")" "1"
check "failed_migration_message" "$(grep -c 'Migration stopped.*Settings → Sync' "$T/out")" "1"

# install.sh reads the same answers file: the SYNC_* keys are valid there.
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/deps.sh"
. "$INSTALLER_LIB/answers.sh"
printf 'SYNC_PEER=192.0.2.9\nSYNC_CODE=ABCD-2345\nSYNC_KINDS=all\nSYNC_MESH_HELP=1\n' > "$T/a1"
check "answers_keys_valid" "$( (answers_load "$T/a1") >/dev/null 2>&1; echo $?)" "0"
# auto would send the code to whatever node answers first on the LAN: not unattended.
printf 'SYNC_PEER=auto\n' > "$T/a4"
check "answers_auto_refused" "$( (answers_load "$T/a4") >/dev/null 2>&1; echo $?)" "2"
printf 'SYNC_PEER=10.0.0.1;reboot\n' > "$T/a2"
check "answers_bad_peer" "$( (answers_load "$T/a2") >/dev/null 2>&1; echo $?)" "2"
printf 'SYNC_KINDS=books,secrets\n' > "$T/a3"
check "answers_bad_kind" "$( (answers_load "$T/a3") >/dev/null 2>&1; echo $?)" "2"
finish
