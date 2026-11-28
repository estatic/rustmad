# Общие функции шаблонов deploy/<svc>/freebsd/provision.sh (PLAN-v4, задача 4).
# Окружение: JAIL — имя джейла в ядре, REPO — корень репозитория rustmad,
# AS_ROOT — повышение прав (по умолчанию doas).
#
# Безопасность: на хосте ничего не пишется и не удаляется в корне джейла.
# Сборка запускает чужой код (build-скрипты crate) от builder; он может подменить
# каталоги ссылками. Поэтому все файловые операции идут внутри джейла (jexec):
# ссылки там разрешаются в пределах джейла. Файлы с хоста — через stdin (put).
# Шаблон идемпотентен: повторный запуск доводит службу до рабочего состояния.
set -eu
: "${JAIL:?JAIL — имя джейла в ядре}" "${REPO:?REPO — корень репозитория}"
AS_ROOT=${AS_ROOT-doas}

# need <ПЕРЕМЕННАЯ> <зачем> — обязательная переменная шаблона.
need() {
    eval "_v=\${$1:-}"
    [ -n "$_v" ] || { echo "provision: нужна переменная $1 ($2)" >&2; exit 2; }
}

in_jail() { $AS_ROOT jexec "$JAIL" "$@"; }
as_user() {
    _u=$1
    shift
    $AS_ROOT jexec -U "$_u" "$JAIL" "$@"
}
pkg_add() { $AS_ROOT pkg -j "$JAIL" install -y "$@"; }

# put <путь в джейле> <права> [владелец[:группа]] < файл — файл с хоста в джейл.
# Пишет root джейла внутри джейла: временный файл, права, владелец, затем mv.
put() {
    # shellcheck disable=SC2016 # переменные раскрывает sh внутри джейла
    in_jail sh -c ': put; d=$1; mkdir -p "$(dirname "$d")" && cat > "$d.new" && chmod "$2" "$d.new" && { [ -z "$3" ] || chown "$3" "$d.new"; } && mv -f "$d.new" "$d"' _ "$1" "$2" "${3:-}"
}

# user_add <имя> <домашний каталог> <оболочка> [-m] — пользователь, если его нет.
user_add() {
    in_jail pw usershow "$1" >/dev/null 2>&1 || in_jail pw useradd "$1" -d "$2" -s "$3" ${4:+"$4"}
}

# svc_up <служба> [переменные rc.conf...] — включить и запустить; запущена — перезапустить.
svc_up() {
    _s=$1
    shift
    in_jail sysrc "${_s}_enable=YES" "$@" >/dev/null
    if in_jail service "$_s" status >/dev/null 2>&1; then
        in_jail service "$_s" restart
    else
        in_jail service "$_s" start
    fi
}

# cargo_build <каталог в джейле> [аргументы cargo] — сборка от builder.
cargo_build() {
    _d=$1
    shift
    as_user builder sh -c "cd $_d && HOME=/home/builder cargo build --release $*"
}

# rust_cleanup <каталог в джейле> — убрать Rust и каталог сборки (внутри джейла).
rust_cleanup() {
    $AS_ROOT pkg -j "$JAIL" delete -y rust
    in_jail rm -rf "$1/target"
}
