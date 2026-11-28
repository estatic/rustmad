# Граф зависимостей служб rustmad (PLAN-v4, задача 5).
# core требует qdrant; llm, kiwix, sausagewiki — по выбору; proxy входит в core.

SERVICES="qdrant llm kiwix sausagewiki core"

# deps_order <svc...> — службы с зависимостями в порядке установки, через пробел.
# Аргументы — слова или список через запятую. Неизвестная служба — выход с кодом 2.
deps_order() {
    _want=" $(printf '%s ' "$@" | tr ',' ' ') "
    for _s in $_want; do
        case " $SERVICES " in
            *" $_s "*) ;;
            *) die 2 "неизвестная служба: $_s (есть: $SERVICES)" ;;
        esac
    done
    case "$_want" in *" core "*) _want="$_want qdrant " ;; esac
    _out=""
    for _s in $SERVICES; do
        case "$_want" in *" $_s "*) _out="${_out:+$_out }$_s" ;; esac
    done
    echo "$_out"
}
