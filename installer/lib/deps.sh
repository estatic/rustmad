# Dependency graph of the rustmad services.
# core needs qdrant; llm, kiwix, sausagewiki are optional; the proxy is part of core.

SERVICES="qdrant llm kiwix sausagewiki core maps"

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
    case "$_want" in *" core "*) _want="$_want qdrant " ;; esac
    _out=""
    for _s in $SERVICES; do
        case "$_want" in *" $_s "*) _out="${_out:+$_out }$_s" ;; esac
    done
    echo "$_out"
}
