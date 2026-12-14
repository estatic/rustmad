# Dependency graph of the rustmad services.
# core needs qdrant when INDEX=qdrant (the default of this function); with INDEX=disk it does not.
# maps need fetch (the download queue); mesh (the mesh BBS) needs only the core; llm, kiwix, sausagewiki are optional; the proxy is part of core.
# mqtt — the bundled broker; it comes before core (the core config holds its address).
# assistant — ZeroClaw (OS image only); after core and llm.
# sync — node sync (rustmad-sync); needs the core (its index and library).

SERVICES="qdrant llm mqtt kiwix sausagewiki core fetch maps mesh sync assistant"

# deps_order <svc...> — services with dependencies in install order, space-separated.
# Arguments — words or a comma-separated list. An unknown service — exit with code 2.
deps_order() {
    _want=" $(printf '%s ' "$@" | tr ',' ' ') "
    for _s in $_want; do
        case " $SERVICES " in
            *" $_s "*) ;;
            *) die 2 "unknown service: $_s (available: $SERVICES)" ;;
        esac
    done
    # The assistant (ZeroClaw, gateway without pairing) only in an OS image: its jail network
    # is internal. It needs the core (tokens, MCP).
    case "$_want" in
        *" assistant "*)
            [ "${RUSTMAD_IMAGE:-0}" = 1 ] ||
                die 2 "assistant: the ZeroClaw jail is installed only in the OS image; connect an existing ZeroClaw with --zeroclaw-url"
            _want="$_want core "
            ;;
    esac
    case "$_want" in *" sync "*) _want="$_want core " ;; esac
    case "$_want" in *" core "*) [ "${INDEX:-qdrant}" = qdrant ] && _want="$_want qdrant " ;; esac
    # Components download through the queue (fetch).
    case "$_want" in *" maps "*) _want="$_want fetch " ;; esac
    # OS image (RUSTMAD_IMAGE=1): components get the bundled broker unless an external one
    # is given (MQTT_EXTERNAL).
    if [ "${RUSTMAD_IMAGE:-0}" = 1 ] && [ -z "${MQTT_EXTERNAL:-}" ]; then
        case "$_want" in *" maps "* | *" fetch "* | *" mesh "*) _want="$_want mqtt " ;; esac
    fi
    _out=""
    for _s in $SERVICES; do
        case "$_want" in *" $_s "*) _out="${_out:+$_out }$_s" ;; esac
    done
    echo "$_out"
}
