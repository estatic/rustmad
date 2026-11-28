# Диалоги установщика: bsddialog; при --yes (UI_YES=1) — значения по умолчанию, без диалогов.
# bsddialog пишет ответ в stderr: потоки меняются местами (3>&1 1>&2 2>&3).

UI_TITLE="rustmad — установка"

ui_msg() {
    if [ "${UI_YES:-0}" = 1 ]; then
        log "$1"
    else
        bsddialog --title "$UI_TITLE" --msgbox "$1" 0 0 || true
    fi
}

# ui_yesno <вопрос> <yes|no — по умолчанию> — код 0: да.
ui_yesno() {
    if [ "${UI_YES:-0}" = 1 ]; then
        [ "$2" = yes ]
    else
        if [ "$2" = no ]; then
            bsddialog --title "$UI_TITLE" --default-no --yesno "$1" 0 0
        else
            bsddialog --title "$UI_TITLE" --yesno "$1" 0 0
        fi
    fi
}

# ui_checklist <текст> <тег> <описание> <on|off> ... — выбранные теги через пробел.
ui_checklist() {
    _text=$1
    shift
    if [ "${UI_YES:-0}" = 1 ]; then
        _sel=""
        while [ $# -ge 3 ]; do
            [ "$3" = on ] && _sel="${_sel:+$_sel }$1"
            shift 3
        done
        echo "$_sel"
    else
        bsddialog --title "$UI_TITLE" --checklist "$_text" 0 0 0 "$@" 3>&1 1>&2 2>&3 | tr -d '"'
    fi
}

# ui_input <вопрос> <по умолчанию> — строка.
ui_input() {
    if [ "${UI_YES:-0}" = 1 ]; then
        echo "$2"
    else
        bsddialog --title "$UI_TITLE" --inputbox "$1" 0 0 "$2" 3>&1 1>&2 2>&3
    fi
}

# ui_password <вопрос> — секрет без эха. При --yes — пусто (секреты только из окружения).
ui_password() {
    if [ "${UI_YES:-0}" = 1 ]; then
        echo ""
    else
        bsddialog --title "$UI_TITLE" --insecure --passwordbox "$1" 0 0 3>&1 1>&2 2>&3
    fi
}

# ui_menu <текст> <по умолчанию> <тег> <описание> ... — выбранный тег.
ui_menu() {
    _text=$1
    _def=$2
    shift 2
    if [ "${UI_YES:-0}" = 1 ]; then
        echo "$_def"
    else
        bsddialog --title "$UI_TITLE" --default-item "$_def" --menu "$_text" 0 0 0 "$@" 3>&1 1>&2 2>&3
    fi
}

# ui_lang — язык приложения: из --lang (UI_LANG) или вопрос; при --yes — пусто (прежний).
ui_lang() {
    if [ -n "${UI_LANG:-}" ]; then
        echo "$UI_LANG"
        return
    fi
    # --yes: не спрашивать и не менять (config_write берёт прежний или ru).
    [ "${UI_YES:-0}" = 1 ] && return 0
    ui_menu "Language / Язык" ru ru "Русский" en "English" pl "Polski (English texts for now)" de "Deutsch (English texts for now)"
}
