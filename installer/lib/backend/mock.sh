# mock driver: for installer tests without a host.
# Each call is a line in RUSTMAD_MOCK_LOG; environment state is files in RUSTMAD_MOCK_DIR.

_mock_log() { printf '%s\n' "$*" >> "${RUSTMAD_MOCK_LOG:?}"; }
_mock_state() { printf '%s/%s\n' "${RUSTMAD_MOCK_DIR:?}" "$1"; }

backend_detect() { return 0; }

backend_create() {
    _mock_log backend_create "$1"
    mkdir -p "$RUSTMAD_MOCK_DIR" "$RUSTMAD_MOCK_DIR/root/$1"
    echo stopped > "$(_mock_state "$1")"
    mkdir -p "$RUSTMAD_MOCK_DIR/addr"
    _n=$(($(find "$RUSTMAD_MOCK_DIR/addr" -type f | wc -l) + 1))
    echo "10.0.0.$_n" > "$RUSTMAD_MOCK_DIR/addr/$1"
    backend_record "$1"
}

backend_start() { _mock_log backend_start "$1"; echo running > "$(_mock_state "$1")"; }
backend_stop() { _mock_log backend_stop "$1"; echo stopped > "$(_mock_state "$1")"; }

backend_status() {
    if [ -f "$(_mock_state "$1")" ]; then cat "$(_mock_state "$1")"; else echo absent; fi
}

# The address is set at creation (10.0.0.<sequence number>) and does not change.
# An environment without a record (created by hand in a test) — 10.0.0.250.
backend_addr() {
    _mock_log backend_addr "$1"
    cat "$RUSTMAD_MOCK_DIR/addr/$1" 2>/dev/null || echo 10.0.0.250
}

backend_destroy() {
    backend_guard "$1"
    _mock_log backend_destroy "$1"
    rm -rf "$(_mock_state "$1")" "$RUSTMAD_MOCK_DIR/root/$1" "$RUSTMAD_MOCK_DIR/addr/$1"
    backend_forget "$1"
}

backend_list() {
    for _f in "${RUSTMAD_MOCK_DIR:-/nonexistent}"/*; do
        [ -f "$_f" ] && basename "$_f"
    done
    return 0
}

# RUSTMAD_MOCK_EXEC=1: run sh, sed and cat "inside" the environment — arguments under
# /usr/local/etc get the environment root in front. Other commands are only logged.
backend_exec() {
    _mock_log backend_exec "$@"
    [ "${RUSTMAD_MOCK_EXEC:-0}" = 1 ] || return 0
    _r=$(backend_root "$1")
    shift
    case $1 in sh | sed | cat) ;; *) return 0 ;; esac
    for _a; do
        shift
        case $_a in
            /usr/local/etc/*) set -- "$@" "$_r$_a" ;;
            *) set -- "$@" "$_a" ;;
        esac
    done
    "$@"
}
backend_root() { echo "$RUSTMAD_MOCK_DIR/root/$1"; }
backend_jail() { echo "$1"; }
backend_ifname() { echo "mock-$1"; }
