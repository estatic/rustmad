# Installer dialogs: bsddialog; with --yes (UI_YES=1) — defaults, no dialogs.
# bsddialog writes the answer to stderr: the streams are swapped (3>&1 1>&2 2>&3).

UI_TITLE="rustmad — install"

ui_msg() {
    if [ "${UI_YES:-0}" = 1 ]; then
        log "$1"
    else
        bsddialog --title "$UI_TITLE" --msgbox "$1" 0 0 || true
    fi
}

# ui_yesno <question> <yes|no — default> — code 0: yes.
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

# ui_checklist <text> <tag> <description> <on|off> ... — selected tags, space-separated.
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

# ui_input <question> <default> — a string.
ui_input() {
    if [ "${UI_YES:-0}" = 1 ]; then
        echo "$2"
    else
        bsddialog --title "$UI_TITLE" --inputbox "$1" 0 0 "$2" 3>&1 1>&2 2>&3
    fi
}

# ui_password <question> — a secret without echo. With --yes — empty (secrets only from the environment).
ui_password() {
    if [ "${UI_YES:-0}" = 1 ]; then
        echo ""
    else
        bsddialog --title "$UI_TITLE" --insecure --passwordbox "$1" 0 0 3>&1 1>&2 2>&3
    fi
}

# ui_menu <text> <default> <tag> <description> ... — the selected tag.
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

# ui_lang — application language: from --lang (UI_LANG) or a question; with --yes — empty (the previous one).
ui_lang() {
    if [ -n "${UI_LANG:-}" ]; then
        echo "$UI_LANG"
        return
    fi
    # --yes: do not ask and do not change (config_write takes the previous one or en).
    [ "${UI_YES:-0}" = 1 ] && return 0
    ui_menu "Language" en en "English" ru "Русский" pl "Polski (English texts for now)" de "Deutsch (English texts for now)"
}
