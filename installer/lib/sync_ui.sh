# First-boot node migration (sourced by rustmad-firstboot.sh, before install.sh): find the
# home node, pair with its code, choose what to take (with disk and GPU warnings), mesh
# help. Sets SYNC_PEER_FILE (paired) and SYNC_KINDS ("" = all). After the install,
# sync_migrate runs the first pull in the sync jail. Nothing here fails the install.
# Screens: bsddialog, Enter keeps the default of each. The answers file: sync_answers.

SYNC_BIN=${RUSTMAD_SYNC_BIN:-/usr/local/share/rustmad/dist/bin/rustmad-sync}
SYNC_STATE=${RUSTMAD_SYNC_STATE:-/var/db/rustmad-installer}
SYNC_TITLE="rustmad — home node"
SYNC_PEER_FILE=""
SYNC_KINDS=""
_sync_target=""
_sync_plan=""

# _sd <bsddialog args> — the answer on stdout (bsddialog writes it to stderr).
_sd() { bsddialog --title "$SYNC_TITLE" "$@" 3>&1 1>&2 2>&3; }
_sync_msg() { _sd --msgbox "$1" 0 0 || true; }

_sync_gib() { awk -v b="$1" 'BEGIN { printf "%.1f GiB", b / 1073741824 }'; }

# _sync_self_url — this node's https URL on the LAN (the address of the default route).
_sync_self_url() {
    if [ -n "${RUSTMAD_SYNC_SELF_URL:-}" ]; then
        echo "$RUSTMAD_SYNC_SELF_URL"
        return
    fi
    _if=$(route -n get default 2>/dev/null | awk '$1 == "interface:" { print $2 }')
    _ip=$(ifconfig "$_if" inet 2>/dev/null | awk '$1 == "inet" { print $2; exit }')
    echo "https://${_ip:-127.0.0.1}"
}

# _sync_not_found <text> — Retry / Give the IP / Skip; prints retry, ip or skip.
_sync_not_found() {
    _sd --default-item retry --menu "$1" 0 0 0 retry "Search again" ip "Give the IP address" skip "Skip: install without the home node" || echo skip
}

# _sync_find — sets _sync_target; code 1: the user skipped.
_sync_find() {
    _how=$(_sd --default-item yes --menu "Search the local network for a rustmad node?" 0 0 0 \
        yes "Yes" ip "I will give the IP address" no "No") || return 1
    while :; do
        case $_how in
            yes)
                _found=$("$SYNC_BIN" discover 2>/dev/null)
                _n=$(printf '%s\n' "$_found" | grep -c '"url"')
                if [ "$_n" -eq 0 ]; then
                    _how=$(_sync_not_found "No rustmad node found on the local network.")
                    continue
                fi
                if [ "$_n" -eq 1 ]; then
                    _url=$(printf '%s' "$_found" | json_get url)
                    _name=$(printf '%s' "$_found" | json_get name)
                    if _sd --yesno "Found the node $_name at $_url. Pair with it?" 0 0; then
                        _sync_target=$_url
                        return 0
                    fi
                    _how=$(_sync_not_found "Choose what to do.")
                    continue
                fi
                set --
                _i=0
                while IFS= read -r _l; do
                    [ -n "$_l" ] || continue
                    _i=$((_i + 1))
                    set -- "$@" "$_i" "$(printf '%s' "$_l" | json_get name) — $(printf '%s' "$_l" | json_get url)"
                done <<EOF
$_found
EOF
                _pick=$(_sd --menu "Several rustmad nodes found. Choose the home node:" 0 0 0 "$@") || {
                    _how=$(_sync_not_found "Choose what to do.")
                    continue
                }
                _sync_target=$(printf '%s\n' "$_found" | sed -n "${_pick}p" | json_get url)
                return 0
                ;;
            ip)
                _ip=$(_sd --inputbox "The IP address of the home node:" 0 0 "") || return 1
                case $_ip in "" | *[!A-Za-z0-9.:-]*)
                    _sync_msg "Not an IP address: $_ip"
                    _how=$(_sync_not_found "Choose what to do.")
                    continue
                    ;;
                esac
                "$SYNC_BIN" check "$_ip" >/dev/null 2>&1
                case $? in
                    0)
                        _sync_target=$_ip
                        return 0
                        ;;
                    4) _sync_msg "The node at $_ip is an old rustmad without sync. Update it first." ;;
                    *) _sync_msg "No rustmad node at $_ip." ;;
                esac
                _how=$(_sync_not_found "Choose what to do.")
                ;;
            *) return 1 ;;
        esac
    done
}

# _sync_pair <target> <code> — writes the peer file; prints nothing; the pair exit code.
_sync_pair() {
    mkdir -p "$SYNC_STATE" && chmod 700 "$SYNC_STATE"
    # The reason of a failure (no answer, wrong code) stays in pair.err for the message.
    (umask 077 && "$SYNC_BIN" pair "$1" "$2" --out "$SYNC_STATE/peer.json" \
        --name "$(hostname -s 2>/dev/null || hostname)" --self-url "$(_sync_self_url)" >/dev/null 2> "$SYNC_STATE/pair.err")
}

# _sync_pair_dialog — code 1: given up.
_sync_pair_dialog() {
    while :; do
        _code=$(_sd --inputbox "The pair code.

On the home node: Settings → Sync → Allow a new node." 0 0 "") || return 1
        _sync_pair "$_sync_target" "$_code"
        case $? in
            0) return 0 ;;
            5) _sync_msg "Wrong code. Type it again." ;;
            6) _sync_msg "The code is expired or used. Ask a new code on the home node." ;;
            7)
                _sync_msg "The home node is already paired with another node. Install without it."
                return 1
                ;;
            *)
                _sync_msg "Pairing failed. Install without the home node. To pair later, run rustmad-sync pair in the rustmad-sync jail (docs/sync.md, Install)."
                return 1
                ;;
        esac
    done
}

# _sync_kind_bytes <kind> — bytes of the kind in the plan.
_sync_kind_bytes() { printf '%s\n' "$_sync_plan" | awk -F'\t' -v k="$1" '$1 == "kind" && $2 == k { print $3 }'; }

# _sync_gpu — code 0: a discrete or Arc graphics card (NVIDIA, AMD, Intel Arc).
_sync_gpu() {
    pciconf -lv 2>/dev/null | awk '
        /^[^ \t]/ { if (disp && (v ~ /NVIDIA|Advanced Micro|AMD|ATI/ || d ~ /Arc/)) f = 1; disp = 0; v = ""; d = "" }
        /^[ \t]+vendor/ { v = $0 }
        /^[ \t]+device/ { d = $0 }
        /^[ \t]+class[ \t]+=[ \t]+display/ { disp = 1 }
        END { if (disp && (v ~ /NVIDIA|Advanced Micro|AMD|ATI/ || d ~ /Arc/)) f = 1; exit !f }'
}

# _sync_choose — sets SYNC_KINDS ("" = all offered). Disk and GPU warnings.
_sync_choose() {
    _sd --infobox "Asking the home node what it has. The first time, it hashes its files: this can take a long time." 0 0 || true
    _sync_plan=$("$SYNC_BIN" plan "$SYNC_STATE/peer.json" --summary 2>/dev/null)
    _offered=$(printf '%s\n' "$_sync_plan" | awk -F'\t' '$1 == "kind" { print $2 }' | tr '\n' ' ')
    [ -n "$_offered" ] || { _sync_msg "The home node offers nothing to take now."; return 0; }
    while :; do
        set --
        for _k in $_offered; do
            case $_k in
                books) _d="Books (all)" ;; uploads) _d="Uploads" ;; index) _d="Search index" ;;
                maps) _d="Maps" ;; models) _d="Models" ;; wiki) _d="Wiki" ;; *) _d=$_k ;;
            esac
            _b=$(_sync_kind_bytes "$_k")
            [ "${_b:-0}" -gt 0 ] && _d="$_d, $(_sync_gib "$_b")"
            set -- "$@" "$_k" "$_d" on
        done
        _sel=$(_sd --checklist "What to take from the home node:" 0 0 0 "$@" | tr -d '"') || _sel=""
        [ -n "$_sel" ] || return 0
        _total=0
        for _k in $_sel; do _total=$((_total + $(_sync_kind_bytes "$_k"))); done
        _need=$((_total + _total / 10))
        _avail=$(zfs list -Hp -o avail "${RUSTMAD_POOL:-zroot}" 2>/dev/null | head -n 1)
        if [ -n "$_avail" ] && [ "$_need" -gt "$_avail" ]; then
            if _sd --yes-label "Choose less" --no-label "Go on anyway" --yesno \
                "Not enough disk space: the selection needs $(_sync_gib "$_need") (with 10 % reserve), free is $(_sync_gib "$_avail")." 0 0; then
                continue
            fi
        fi
        break
    done
    case " $_sel " in *" models "*)
        if ! _sync_gpu; then
            _mem=$(sysctl -n hw.physmem 2>/dev/null || echo 0)
            printf '%s\n' "$_sync_plan" | awk -F'\t' '$1 == "model" && $2 == "chat" { print $3 "\t" $4 }' > "$SYNC_STATE/models.tmp"
            while IFS="$(printf '\t')" read -r _b _id; do
                if [ "$_b" -gt 5368709120 ] || [ "$_b" -gt $((_mem / 2)) ]; then
                    _sync_msg "The chat model $_id is $(_sync_gib "$_b"). On this machine without a graphics card it answers slowly. It is still taken."
                fi
            done < "$SYNC_STATE/models.tmp"
            rm -f "$SYNC_STATE/models.tmp"
        fi
        ;;
    esac
    _all=1
    for _k in $_offered; do
        case " $_sel " in *" $_k "*) ;; *) _all=0 ;; esac
    done
    [ "$_all" = 1 ] && SYNC_KINDS="" || SYNC_KINDS=$(printf '%s' "$_sel" | tr ' ' ',')
}

sync_mesh_text="To keep a link with the home node over Meshtastic or MeshCore radio:
1. Install the Meshtastic or MeshCore app on your phone.
2. Set the radio to the home channel and its key.
3. Add the home BBS node to the favourites.
4. Send: help
5. On the home node add this radio to the BBS allowlist (Settings → Mesh). Without it only public sources answer."

# sync_screens — the dialogs; sets SYNC_PEER_FILE and SYNC_KINDS.
sync_screens() {
    _sync_find || return 0
    _sync_pair_dialog || return 0
    SYNC_PEER_FILE=$SYNC_STATE/peer.json
    _sync_choose
    if _sd --yesno "Keep a link with the home node over Meshtastic/MeshCore?" 0 0; then
        _sync_msg "$sync_mesh_text"
    fi
}

# sync_answers <file> — the same without dialogs: SYNC_PEER (IP | empty = no),
# SYNC_CODE, SYNC_KINDS (all | a,b), SYNC_MESH_HELP (0/1). install.sh checks the values.
sync_answers() {
    _get() { tr -d '\r' < "$1" | sed -n "s/^$2=//p" | head -n 1; }
    _peer=$(_get "$1" SYNC_PEER)
    [ -n "$_peer" ] || return 0
    _code=$(_get "$1" SYNC_CODE)
    [ -n "$_code" ] || { echo "rustmad: SYNC_PEER without SYNC_CODE: install without the home node"; return 0; }
    # No search here: the code would go to whatever node answers first on the LAN, and
    # nothing would show the user which node that was. An explicit address only.
    if [ "$_peer" = auto ]; then
        echo "rustmad: SYNC_PEER=auto is not used without the screens: give the IP of the home node; install without it"
        return 0
    fi
    if ! _sync_pair "$_peer" "$_code"; then
        _why=$(tail -n 1 "$SYNC_STATE/pair.err" 2>/dev/null)
        echo "rustmad: pairing with $_peer failed: ${_why:-no reason}; install without the home node"
        return 0
    fi
    SYNC_PEER_FILE=$SYNC_STATE/peer.json
    _k=$(_get "$1" SYNC_KINDS)
    case $_k in "" | all) SYNC_KINDS="" ;; *) SYNC_KINDS=$_k ;; esac
    [ "$(_get "$1" SYNC_MESH_HELP)" = 1 ] && echo "$sync_mesh_text"
    return 0
}

# sync_migrate — the first pull in the sync jail (as the rustmad user, the owner of the data), progress on the console. Code 0 always;
# on failure a message: the next sync resumes it.
sync_migrate() {
    [ -n "$SYNC_PEER_FILE" ] || return 0
    set -- run --config /usr/local/etc/rustmad/sync.toml --first
    [ -z "$SYNC_KINDS" ] || set -- "$@" --kinds "$SYNC_KINDS"
    echo "rustmad: taking the data of the home node..."
    _rcf=$SYNC_STATE/migrate.rc
    { jexec -U rustmad rustmad-sync rustmad-sync "$@" 2>&1; echo $? > "$_rcf"; } | tee -a "${RUSTMAD_CONSOLE:-/dev/console}" > "$SYNC_STATE/migrate.log" 2>/dev/null
    _rc=$(cat "$_rcf" 2>/dev/null || echo 1)
    rm -f "$_rcf"
    if [ "$_rc" != 0 ]; then
        # The "error" of the run report; else the last line that is not JSON.
        _why=$(sed -n 's/^ *"error": "\(.*\)",\{0,1\}$/\1/p' "$SYNC_STATE/migrate.log" 2>/dev/null | tail -n 1)
        [ -n "$_why" ] || _why=$(grep -v '^ *[][{}"]' "$SYNC_STATE/migrate.log" 2>/dev/null | tail -n 1)
        echo "rustmad: Migration stopped: ${_why:-code $_rc}; it resumes from Settings → Sync"
    fi
    return 0
}
