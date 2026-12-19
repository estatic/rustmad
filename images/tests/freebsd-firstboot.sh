#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# rustmad-firstboot.sh: runs the installer once (answers file or dialogs), offers a re-run.
set -u
S=$(cd "$(dirname "$0")/../freebsd/overlay/usr/local/libexec" && pwd)/rustmad-firstboot.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fail=0
check() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got [$2], want [$3]"; fail=1; fi; }
# The fake installer logs its arguments and the image env; it fails while $T/fail-left > 0.
cat > "$T/install.sh" <<F
#!/bin/sh
echo "install \$* IMAGE=\${RUSTMAD_IMAGE:-} BACKEND=\${RUSTMAD_BACKEND:-}" >> "$T/calls"
echo "installer step: jails"
echo "\$PATH" > "$T/path"
# A service the installer starts may keep its stdout (daemon without -f).
[ ! -f "$T/hold-stdout" ] || sleep 20 &
n=\$(cat "$T/fail-left" 2>/dev/null || echo 0)
if [ "\$n" -gt 0 ]; then echo \$((n - 1)) > "$T/fail-left"; echo "boom: jail failed"; exit 1; fi
exit 0
F
printf 'RUSTMAD_IMAGE=1\nRUSTMAD_BACKEND=jail\n' > "$T/image.env"
run() {
    RUSTMAD_FIRSTBOOT_MARKER="$T/state/.image-installed" RUSTMAD_ANSWERS="$T/answers" \
        RUSTMAD_IMAGE_ENV="$T/image.env" RUSTMAD_INSTALLER="$T/install.sh" \
        RUSTMAD_FIRSTBOOT_LOG="$T/fb.log" RUSTMAD_CONSOLE="$T/console" RUSTMAD_CONFIG="$T/rustmad.toml" sh "$S"
}
reset() { rm -rf "$T/state" "$T/calls" "$T/answers" "$T/fail-left" "$T/console" "$T/fb.log"; }

reset; mkdir -p "$T/state"; : > "$T/state/.image-installed"
run < /dev/null > "$T/out" 2>&1
check "firstboot_marker_skips" "$([ -f "$T/calls" ] && echo called || echo skipped) $?" "skipped 0"

reset; echo 'LANG=en' > "$T/answers"
run < /dev/null > "$T/out" 2>&1
check "firstboot_answers_exit" "$?" "0"
check "firstboot_answers_file_used" "$(cat "$T/calls")" "install --answers=$T/answers IMAGE=1 BACKEND=jail"
check "firstboot_marker_written" "$([ -f "$T/state/.image-installed" ] && echo yes)" "yes"
check "firstboot_done_line" "$(grep -c '^RUSTMAD-INSTALL-DONE$' "$T/console")" "1"
# Unattended: the installer output goes to the log and to the console (the serial line in CI),
# so a stuck install shows where it stands.
check "firstboot_answers_output_console" "$(grep -c '^installer step: jails$' "$T/console") $(grep -c '^installer step: jails$' "$T/fb.log")" "1 1"
# A slow machine (CI runner): the copier starts after the installer wrote and ended.
# No line of the installer may be lost, at the start or at the end.
mkdir -p "$T/slow"; rt=$(command -v tail)
printf '#!/bin/sh\nsleep 1\nexec %s "$@"\n' "$rt" > "$T/slow/tail"; chmod +x "$T/slow/tail"
reset; echo 'LANG=en' > "$T/answers"
PATH="$T/slow:$PATH" run < /dev/null > "$T/out" 2>&1
check "firstboot_slow_output_console" "$(grep -c '^installer step: jails$' "$T/console")" "1"
check "firstboot_answers_start_console" "$(grep -c '^rustmad: installing with the answers file' "$T/console")" "1"
# A process left with the installer stdout does not stop the first boot.
reset; echo 'LANG=en' > "$T/answers"; : > "$T/hold-stdout"
s0=$(date +%s); run < /dev/null > "$T/out" 2>&1; s1=$(date +%s)
rm -f "$T/hold-stdout"
check "firstboot_held_stdout_ends" "$([ $((s1 - s0)) -lt 15 ] && echo yes) $(grep -c '^RUSTMAD-INSTALL-DONE$' "$T/console")" "yes 1"
# Every machine of the image is named freebsd; pairing refuses two nodes with one name: the
# first boot gives the machine a name of its own, once.
mkdir -p "$T/fbin"
cat > "$T/fbin/hostname" <<F
#!/bin/sh
if [ "\$#" = 0 ] || [ "\$1" = -s ]; then cat "$T/hn"; else echo "\$1" > "$T/hn"; fi
F
printf '#!/bin/sh\necho "sysrc $*" >> "%s/sysrc.log"\n' "$T" > "$T/fbin/sysrc"
chmod +x "$T/fbin/hostname" "$T/fbin/sysrc"
reset; echo 'LANG=en' > "$T/answers"; echo freebsd > "$T/hn"; rm -f "$T/sysrc.log"
PATH="$T/fbin:$PATH" run < /dev/null > "$T/out" 2>&1
check "firstboot_own_hostname" "$(grep -cE '^rustmad-[0-9a-f]{6}$' "$T/hn") $(grep -cE '^sysrc hostname=rustmad-[0-9a-f]{6}$' "$T/sysrc.log")" "1 1"
reset; echo 'LANG=en' > "$T/answers"; echo home1 > "$T/hn"; rm -f "$T/sysrc.log"
PATH="$T/fbin:$PATH" run < /dev/null > "$T/out" 2>&1
check "firstboot_keeps_given_hostname" "$(cat "$T/hn") $([ -f "$T/sysrc.log" ] && echo changed || echo kept)" "home1 kept"
# rc(8) starts it with PATH=/sbin:/bin:/usr/sbin:/usr/bin: the installer and jexec need the
# packages in /usr/local (mosquitto_passwd, indexinfo of the pkg scripts).
reset; echo 'LANG=en' > "$T/answers"
PATH=/sbin:/bin:/usr/sbin:/usr/bin run < /dev/null > "$T/out" 2>&1
check "firstboot_path_has_local" "$(tr ':' '\n' < "$T/path" | grep -cx '/usr/local/s\{0,1\}bin')" "2"

reset
run < /dev/null > "$T/out" 2>&1
check "firstboot_dialogs_without_answers" "$(cat "$T/calls")" "install  IMAGE=1 BACKEND=jail"

# Dialogs (no answers file): a failure offers a re-run on the terminal.
reset; echo 1 > "$T/fail-left"
printf 'y\n' | run > "$T/out" 2>&1
check "firstboot_failure_offers_rerun" "$(grep -c '^install ' "$T/calls") $(grep -c 'Run the installer again' "$T/out")" "2 1"
check "firstboot_failure_shows_log" "$(grep -c 'boom: jail failed' "$T/out")" "1"
check "firstboot_rerun_marker_once" "$([ -f "$T/state/.image-installed" ] && echo yes) $(grep -c '^RUSTMAD-INSTALL-DONE$' "$T/console")" "yes 1"

reset; echo 1 > "$T/fail-left"
printf 'n\n' | run > "$T/out" 2>&1
check "firstboot_no_rerun_exit_1" "$?" "1"
check "firstboot_failed_line" "$(grep -c '^RUSTMAD-INSTALL-FAILED$' "$T/console")" "1"
check "firstboot_failed_no_marker" "$([ -f "$T/state/.image-installed" ] && echo yes || echo no)" "no"

# No terminal answer (EOF): no endless loop, FAILED.
reset; echo 5 > "$T/fail-left"
run < /dev/null > "$T/out" 2>&1
check "firstboot_eof_stops" "$? $(grep -c '^install ' "$T/calls")" "1 1"

# Answers file: nobody is at the terminal (CI waited 40 min on the question). A failure asks
# nothing: the code and FAILED go to the console; the next boot runs the installer again.
reset; echo 'LANG=en' > "$T/answers"; echo 5 > "$T/fail-left"
printf 'y\ny\n' | run > "$T/out" 2>&1
check "firstboot_answers_failure_no_question" "$? $(grep -c '^install ' "$T/calls") $(grep -c 'Run the installer again' "$T/out")" "1 1 0"
check "firstboot_answers_failure_console" "$(grep -c 'the installer failed (code 1)' "$T/console") $(grep -c '^RUSTMAD-INSTALL-FAILED$' "$T/console")" "1 1"
# SMOKE=1 in the answers file (CI only): the ops token goes to the console for the checks.
printf 'ops_token = "%s"\n' "0123abcd" > "$T/rustmad.toml"
reset; printf 'LANG=en\nSMOKE=1\n' > "$T/answers"
run < /dev/null > "$T/out" 2>&1
check "firstboot_smoke_token" "$(grep -c '^RUSTMAD-SMOKE-TOKEN=0123abcd$' "$T/console")" "1"
# SMOKE=1 with rustmad-smoke/ next to the answers file: its files go into the jails (CI fills
# the home node of the migration test).
mkdir -p "$T/bin" "$T/rustmad-smoke/library" "$T/rustmad-smoke/models/chat"
printf '#!/bin/sh\necho "jexec $*" >> "%s/calls"; cat > /dev/null\n' "$T" > "$T/bin/jexec"; chmod +x "$T/bin/jexec"
echo zim > "$T/rustmad-smoke/library/tiny.zim"; echo gguf > "$T/rustmad-smoke/models/chat/tiny.gguf"
reset; printf 'LANG=en\nSMOKE=1\n' > "$T/answers"
PATH="$T/bin:$PATH" run < /dev/null > "$T/out" 2>&1
check "firstboot_smoke_book" "$(grep -c '^jexec rustmad-core sh -c .* /var/db/rustmad/library/tiny.zim$' "$T/calls")" "1"
check "firstboot_smoke_model" "$(grep -c '^jexec rustmad-llm sh -c .* /var/db/rustmad-llm/models/chat/tiny.gguf$' "$T/calls")" "1"
reset; printf 'LANG=en\n' > "$T/answers"
PATH="$T/bin:$PATH" run < /dev/null > "$T/out" 2>&1
check "firstboot_no_smoke_no_fill" "$(grep -c '^jexec' "$T/calls")" "0"
rm -rf "$T/rustmad-smoke"
reset; printf 'LANG=en\n' > "$T/answers"
run < /dev/null > "$T/out" 2>&1
check "firstboot_no_smoke_no_token" "$(grep -c 'SMOKE-TOKEN\|0123abcd' "$T/console" "$T/out" | awk -F: '{ s += $2 } END { print s }')" "0"
exit "$fail"
