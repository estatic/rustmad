# The answers file of the OS image (install.sh --answers=<file>): KEY=value lines, # comments,
# empty lines; Windows line ends are fine (the file is edited on any computer). Every line is
# checked before anything is changed; a bad line stops the installer (code 2) with its number.
# Keys: LANG, SERVICES, MESH_NODE_URL, PROVIDER_URL (a URL or "local"), INDEX; the home node
# (rustmad-firstboot.sh reads them, here they are only checked): SYNC_PEER (the address
# of the home node), SYNC_CODE, SYNC_KINDS (all or a,b of books uploads index maps models wiki),
# SYNC_MESH_HELP (0 or 1).

# answers_load <file> — check the file, then set the installer options; --yes from here on.
# shellcheck disable=SC2034 # install.sh reads the opt_* variables
answers_load() {
    [ -f "$1" ] && [ -r "$1" ] || die 2 "answers: no file $1"
    _n=0
    _seen=" "
    # The last line may have no line end.
    while IFS= read -r _l || [ -n "$_l" ]; do
        _n=$((_n + 1))
        _l=$(printf '%s' "$_l" | tr -d '\r')
        case $_l in "" | "#"*) continue ;; esac
        case $_l in *=*) ;; *) die 2 "answers line $_n: not KEY=value" ;; esac
        _k=${_l%%=*}
        _v=${_l#*=}
        case $_seen in *" $_k "*) die 2 "answers line $_n: $_k given twice" ;; esac
        _seen="$_seen$_k "
        case $_k in
            LANG)
                case $_v in en | ru | pl | de) ;; *) die 2 "answers line $_n: LANG is en, ru, pl or de, not $_v" ;; esac
                _a_lang=$_v
                ;;
            SERVICES)
                [ -n "$_v" ] || die 2 "answers line $_n: SERVICES is empty"
                for _s in $(printf '%s' "$_v" | tr ',' ' '); do
                    case " $SERVICES " in
                        *" $_s "*) ;;
                        *) die 2 "answers line $_n: unknown service $_s (available: $SERVICES)" ;;
                    esac
                done
                _a_services=$_v
                ;;
            MESH_NODE_URL)
                _valid_base_url "$_v" || die 2 "answers line $_n: MESH_NODE_URL needs http:// or https://, no spaces"
                _a_mesh=$_v
                ;;
            PROVIDER_URL)
                [ "$_v" = local ] || _valid_base_url "$_v" ||
                    die 2 "answers line $_n: PROVIDER_URL is local or an http(s) URL"
                _a_provider=$_v
                ;;
            INDEX)
                case $_v in disk | qdrant) ;; *) die 2 "answers line $_n: INDEX is disk or qdrant, not $_v" ;; esac
                _a_index=$_v
                ;;
            SYNC_PEER)
                # No "auto": unattended, the code would go to the first node that answers.
                case $_v in "" | auto | *[!A-Za-z0-9.:-]*) die 2 "answers line $_n: SYNC_PEER is the IP address of the home node" ;; esac
                ;;
            SYNC_CODE)
                case $_v in "" | *[!A-Za-z0-9\ -]*) die 2 "answers line $_n: SYNC_CODE: letters, digits, - and spaces" ;; esac
                [ "${#_v}" -le 16 ] || die 2 "answers line $_n: SYNC_CODE is too long"
                ;;
            SYNC_KINDS)
                [ -n "$_v" ] || die 2 "answers line $_n: SYNC_KINDS is empty"
                [ "$_v" = all ] || for _s in $(printf '%s' "$_v" | tr ',' ' '); do
                    case $_s in books | uploads | index | maps | models | wiki) ;;
                        *) die 2 "answers line $_n: SYNC_KINDS: unknown kind $_s (all, books, uploads, index, maps, models, wiki)" ;;
                    esac
                done
                ;;
            SYNC_MESH_HELP)
                case $_v in 0 | 1) ;; *) die 2 "answers line $_n: SYNC_MESH_HELP is 0 or 1" ;; esac
                ;;
            SMOKE)
                # The CI smoke test: the first-boot script prints the ops token. Nothing else.
                [ "$_v" = 1 ] || die 2 "answers line $_n: SMOKE is 1 (CI only)"
                ;;
            *) die 2 "answers line $_n: unknown key $_k (keys: LANG SERVICES MESH_NODE_URL PROVIDER_URL INDEX SYNC_PEER SYNC_CODE SYNC_KINDS SYNC_MESH_HELP)" ;;
        esac
    done < "$1"
    # All lines are good: apply them (command-line flags given before stay unless set here).
    [ -z "${_a_lang:-}" ] || { UI_LANG=$_a_lang; export UI_LANG; }
    [ -z "${_a_services:-}" ] || opt_services=$_a_services
    [ -z "${_a_mesh:-}" ] || { MESH_NODE_URL=$_a_mesh; export MESH_NODE_URL; }
    case ${_a_provider:-} in
        "") ;;
        local) opt_provider=local ;;
        *) opt_provider_url=$_a_provider ;;
    esac
    [ -z "${_a_index:-}" ] || opt_index=$_a_index
    UI_YES=1
    export UI_YES
}
