# Dependency graph of the rustmad services.
# core needs qdrant when INDEX=qdrant (the default of this function); with INDEX=disk it does not.
# maps need fetch (the download queue); mesh (the mesh BBS) needs only the core; llm, kiwix, sausagewiki are optional; the proxy is part of core.

SERVICES="qdrant llm kiwix sausagewiki core fetch maps mesh"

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
    case "$_want" in *" core "*) [ "${INDEX:-qdrant}" = qdrant ] && _want="$_want qdrant " ;; esac
    # Components download through the queue (fetch).
    case "$_want" in *" maps "*) _want="$_want fetch " ;; esac
    _out=""
    for _s in $SERVICES; do
        case "$_want" in *" $_s "*) _out="${_out:+$_out }$_s" ;; esac
    done
    echo "$_out"
}
