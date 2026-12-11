#!/bin/sh
# shellcheck disable=SC2016 # fake program bodies are in single quotes on purpose
# The templates deploy/<svc>/freebsd/provision.sh: the command sequence (programs are fakes).
# Security: nothing is written into the jail root from the host — all file operations
# run inside the jail (jexec), files from the host go through stdin (the put function).
. "$(dirname "$0")/lib.sh"
REPO=$(cd "$INSTALLER/.." && pwd)
CALLS=$TMP/calls
PUT=$TMP/put
export CALLS PUT
for p in pkg install fetch tar git rm; do
    fake "$p" "echo \"$p \$*\" >> \"\$CALLS\"; [ -z \"\${JAIL+x}\" ] || echo \"JAIL in the environment\" >> \"\$CALLS\""
done
fake git 'echo "git $*" >> "$CALLS"; echo archive-stream'
# jexec: services are not running, users do not exist. put (": put;") — stdin into $PUT/<path>.
# tar from a pipe (git archive | tar): first read stdin to the end, then write the log —
# otherwise the tar line can overtake the git line (a race; the "core" test was flaky).
fake jexec 'case "$*" in *" tar -xf - "*) cat > /dev/null ;; esac
echo "jexec $*" >> "$CALLS"
[ -z "${JAIL+x}" ] || echo "JAIL in the environment" >> "$CALLS"
case "$*" in
    *": put;"*) shift 4; d=$2; mkdir -p "$PUT$(dirname "$d")"; cat > "$PUT$d" ;;
    *" service "*" status") exit 1 ;;
    *" pw usershow "*) exit 1 ;;
    *" test -x "* | *" test -f "*) exit 1 ;;
esac
exit 0'

run() {
    _s=$1
    shift
    : > "$CALLS"
    /bin/rm -rf "$PUT"
    env JAIL=J REPO="$REPO" AS_ROOT= "$@" sh "$REPO/deploy/$_s/freebsd/provision.sh" > "$TMP/out" 2>&1
}
in_order() {
    _last=0
    for _p; do
        _n=$(grep -nF -- "$_p" "$CALLS" | head -1 | cut -d: -f1)
        [ -n "$_n" ] || { echo "missing: $_p"; return; }
        [ "$_n" -gt "$_last" ] || { echo "order: $_p"; return; }
        _last=$_n
    done
    echo yes
}
# No host program (other than jexec/pkg) touches the jail files.
host_safe() { grep -v '^jexec \|^pkg \|^git ' "$CALLS" | grep -c . ; }
put_of() { cat "$PUT$1" 2>/dev/null; }

run qdrant
check "qdrant" "$(in_order 'pkg -j J install -y qdrant' 'jexec J sysrc qdrant_enable=YES' 'jexec J service qdrant start')" "yes"
check "qdrant_no_host_ops" "$(host_safe)" "0"

run llm
check "llm" "$(in_order 'pkg -j J install -y ollama' 'jexec J sysrc ollama_enable=YES ollama_use_vulkan=0 ollama_env=OLLAMA_HOST=0.0.0.0:11434' 'jexec J service ollama start' 'jexec J ollama pull nomic-embed-text' 'jexec J ollama pull qwen3:8b')" "yes"
run llm LLM_MODELS="a b"
check "llm_models_override" "$(grep -c 'ollama pull' "$CALLS")" "2"

run kiwix
check "kiwix" "$(in_order 'pkg -j J install -y kiwix-tools' 'jexec J pw useradd kiwix -d /var/db/kiwix -s /usr/sbin/nologin' 'jexec J install -d -o kiwix /var/db/kiwix /var/db/kiwix/zim' 'jexec J install -d -o root -m 755 /var/db/kiwix/shared' 'jexec J sysrc kiwix_serve_enable=YES kiwix_serve_port=8080' 'jexec J service kiwix_serve start')" "yes"
check "kiwix_rc_put" "$(put_of /usr/local/etc/rc.d/kiwix_serve)" "$(cat "$REPO/deploy/kiwix/freebsd/rc.d/kiwix_serve")"
check "kiwix_sync_put" "$(put_of /usr/local/libexec/kiwix-sync.sh)" "$(cat "$REPO/deploy/kiwix/freebsd/kiwix-sync.sh")"
check "kiwix_sync_cron" "$(put_of /etc/cron.d/kiwix-sync)" "* * * * * kiwix /usr/local/libexec/kiwix-sync.sh"
check "kiwix_empty_library" "$(put_of /var/db/kiwix/library.xml)" '<library version="20110515"></library>'
check "kiwix_library_owner" "$(grep -c '_ /var/db/kiwix/library.xml 644 kiwix$' "$CALLS")" "1"
check "kiwix_library_before_start" "$(in_order '/var/db/kiwix/library.xml' 'service kiwix_serve start')" "yes"
check "kiwix_no_host_ops" "$(host_safe)" "0"

run sausagewiki
check "sausagewiki_needs_addr" "$(grep -c 'WIKI_ADDR' "$TMP/out")" "1"
run sausagewiki WIKI_ADDR=10.0.0.5
check "sausagewiki" "$(in_order 'pkg -j J install -y rust' 'jexec J pw useradd sausagewiki' 'jexec J pw useradd builder -d /home/builder -s /bin/sh -m' 'jexec -U builder J fetch -o /home/builder/sw.tar.gz https://github.com/maghoff/sausagewiki/archive/b034dcf61ab299f48b6dce4bad15745e31fc0bca.tar.gz' '9b05061198af6c9c22365f3d92a9ffd66f5c3ee0aefb89a0c45bcdfc9908eb57' 'jexec -U builder J tar -xf /home/builder/sw.tar.gz -C /home/builder/src-sw --strip-components 1' 'jexec -U builder J sh -c cd /home/builder/src-sw && HOME=/home/builder cargo build --release' 'jexec J install -m 755 /home/builder/src-sw/target/release/sausagewiki /usr/local/bin/sausagewiki' 'jexec J sysrc sausagewiki_enable=YES sausagewiki_address=10.0.0.5 sausagewiki_port=8080' 'jexec J service sausagewiki start')" "yes"
check "sausagewiki_rust_removed_after_build" "$(in_order 'cargo build' 'pkg -j J delete -y rust' 'jexec J rm -rf /home/builder/src-sw/target')" "yes"
check "sausagewiki_no_host_ops" "$(host_safe)" "0"

printf 'listen = "127.0.0.1:8090"\n' > "$TMP/core.toml"
run rustmad-core
check "core_needs_toml" "$(grep -c 'CORE_TOML' "$TMP/out")" "1"
run rustmad-core CORE_TOML="$TMP/core.toml"
check "core" "$(in_order 'pkg -j J install -y rust' 'jexec J pw useradd rustmad -d /var/db/rustmad -s /usr/sbin/nologin' 'jexec J rm -rf /home/builder/rustmad' 'archive --prefix=rustmad/ HEAD' 'jexec -U builder J tar -xf - -C /home/builder' 'cargo build --release -p rustmad-core' 'jexec J install -m 755 /home/builder/rustmad/target/release/rustmad-core /usr/local/bin/rustmad-core' 'jexec J install -d -o rustmad -m 750 /var/db/rustmad /var/db/rustmad/library' 'jexec J sysrc rustmad_enable=YES' 'jexec J service rustmad start')" "yes"
check "core_toml_put_640_root_rustmad" "$(grep -c '_ /usr/local/etc/rustmad/rustmad.toml 640 root:rustmad$' "$CALLS")" "1"
check "core_toml_content" "$(put_of /usr/local/etc/rustmad/rustmad.toml)" 'listen = "127.0.0.1:8090"'
check "core_theme" "$(put_of /var/db/rustmad/themes/terminal/theme.css)" "$(cat "$REPO/themes/terminal/theme.css")"
check "core_rust_removed_after_build" "$(in_order 'cargo build' 'pkg -j J delete -y rust' 'jexec J rm -rf /home/builder/rustmad/target')" "yes"
check "core_no_host_ops" "$(host_safe)" "0"

printf 'listen = "0.0.0.0:8096"\n' > "$TMP/maps.toml"
run rustmad-maps
check "maps_needs_toml" "$(grep -c 'MAPS_TOML' "$TMP/out")" "1"
run rustmad-maps MAPS_TOML="$TMP/maps.toml" RUSTMAD_UID=8090
check "maps_pbf_dir" "$(grep -c 'jexec J install -d -o rustmad -m 750 /var/db/rustmad-maps/pbf' "$CALLS")" "1"
check "maps_uid" "$(grep -c 'jexec J pw useradd rustmad -u 8090 -d /var/db/rustmad-maps -s /usr/sbin/nologin' "$CALLS")" "1"
run rustmad-maps MAPS_TOML="$TMP/maps.toml"
check "maps" "$(in_order 'pkg -j J install -y rust' 'jexec J pw useradd rustmad -d /var/db/rustmad-maps -s /usr/sbin/nologin' 'archive --prefix=rustmad/ HEAD' 'cargo build --release -p rustmad-maps' 'cargo install --locked versatiles@5.16.0 --root /home/builder/vt' 'jexec J install -m 755 /home/builder/rustmad/target/release/rustmad-maps /usr/local/bin/rustmad-maps' 'jexec J install -m 755 /home/builder/vt/bin/versatiles /usr/local/bin/versatiles' 'jexec J install -d -o rustmad -m 750 /var/db/rustmad-maps' 'jexec -U rustmad J /usr/local/bin/rustmad-maps fetch-assets /usr/local/etc/rustmad/maps.toml' 'jexec J sysrc rustmad_maps_enable=YES')" "yes"
check "maps_not_started_before_token" "$(grep -c 'service rustmad_maps' "$CALLS")" "0"
check "maps_toml_put_640_root_rustmad" "$(grep -c '_ /usr/local/etc/rustmad/maps.toml 640 root:rustmad$' "$CALLS")" "1"
check "maps_rcd" "$(put_of /usr/local/etc/rc.d/rustmad_maps | grep -c '^rcvar=rustmad_maps_enable$')" "1"
check "maps_no_host_ops" "$(host_safe)" "0"

printf 'listen = "0.0.0.0:8097"\n' > "$TMP/fetch.toml"
run rustmad-fetch RUSTMAD_UID=8090
check "fetch_needs_toml" "$(grep -c 'FETCH_TOML' "$TMP/out")" "1"
run rustmad-fetch FETCH_TOML="$TMP/fetch.toml"
check "fetch_needs_uid" "$(grep -c 'RUSTMAD_UID' "$TMP/out")" "1"
run rustmad-fetch FETCH_TOML="$TMP/fetch.toml" RUSTMAD_UID=8090
check "fetch" "$(in_order 'pkg -j J install -y rust curl' 'jexec J pw useradd rustmad -u 8090 -d /var/db/rustmad-fetch -s /usr/sbin/nologin' 'archive --prefix=rustmad/ HEAD' 'cargo build --release -p rustmad-fetch' 'jexec J install -m 755 /home/builder/rustmad/target/release/rustmad-fetch /usr/local/bin/rustmad-fetch' 'jexec J install -d -o root -g rustmad -m 750 /var/db/rustmad-fetch' 'jexec J install -d -o rustmad -m 750 /var/db/rustmad-fetch/state' 'jexec J install -d -o root -m 755 /var/db/rustmad-fetch/data' 'jexec J sysrc rustmad_fetch_enable=YES')" "yes"
check "fetch_not_started_before_token" "$(grep -c 'service rustmad_fetch' "$CALLS")" "0"
check "fetch_toml_put_640_root_rustmad" "$(grep -c '_ /usr/local/etc/rustmad/fetch.toml 640 root:rustmad$' "$CALLS")" "1"
check "fetch_rcd" "$(put_of /usr/local/etc/rc.d/rustmad_fetch | grep -c '^rcvar=rustmad_fetch_enable$')" "1"

check "fetch_curl_ssh_checked" "$(grep -c 'curl -V' "$CALLS")" "1"
check "fetch_no_host_ops" "$(host_safe)" "0"

run proxy KIWIX_ADDR=10.0.0.7 WIKI_ADDR=10.0.0.8
check "proxy" "$(in_order 'pkg -j J install -y nginx' 'jexec J sh /root/proxy/gen-cert.sh' 'jexec J nginx -t' 'jexec J sysrc nginx_enable=YES' 'jexec J service nginx start')" "yes"
conf=$(put_of /usr/local/etc/nginx/nginx.conf)
case "$conf" in *"proxy_pass http://10.0.0.7:8080;"*"proxy_pass http://10.0.0.8:8080;"*) r=yes ;; *) r=no ;; esac
check "proxy_addrs_substituted" "$r" "yes"
case "$conf" in *10.10.0.212* | *10.10.0.226*) r=no ;; *) r=yes ;; esac
check "proxy_no_hardcoded_lan_ips" "$r" "yes"
case "$conf" in *"location ^~ /c/maps/public/ {"*"burst=400"*) r=yes ;; *) r=no ;; esac
check "proxy_map_tiles_larger_burst" "$r" "yes"
# Upload: a rate limit and a limit of parallel streams per IP (the disk cannot be filled in parallel).
up=$(printf '%s\n' "$conf" | awk '/location = \/ops\/upload/ { f = 1 } f { print } f && /}/ { exit }')
case "$up" in *"limit_req zone=upload"*"limit_conn upload_conn 2;"*) r=yes ;; *) r=no ;; esac
check "proxy_upload_limited" "$r" "yes"
check "proxy_no_host_ops" "$(host_safe)" "0"
printf 'listen = "0.0.0.0:8098"\n' > "$TMP/mesh.toml"
run rustmad-mesh
check "mesh_needs_toml" "$(grep -c 'MESH_TOML' "$TMP/out")" "1"
run rustmad-mesh MESH_TOML="$TMP/mesh.toml"
check "mesh" "$(in_order 'pkg -j J install -y rust' 'jexec J pw useradd rustmad -d /var/db/rustmad-mesh -s /usr/sbin/nologin' 'archive --prefix=rustmad/ HEAD' 'cargo build --release -p rustmad-mesh' 'jexec J install -m 755 /home/builder/rustmad/target/release/rustmad-mesh /usr/local/bin/rustmad-mesh' 'jexec J install -d -o rustmad -m 750 /var/db/rustmad-mesh' 'jexec J sysrc rustmad_mesh_enable=YES')" "yes"
check "mesh_not_started_before_token" "$(grep -c 'service rustmad_mesh' "$CALLS")" "0"
check "mesh_toml_put_640_root_rustmad" "$(grep -c '_ /usr/local/etc/rustmad/mesh.toml 640 root:rustmad$' "$CALLS")" "1"
# service(8) of FreeBSD 15 reads JAIL from the environment and re-runs itself through
# jexec: inside the jail that fails ('jail not found') — package scripts, ldconfig.
check "jail_not_exported" "$(grep -c '^JAIL in the environment$' "$CALLS")" "0"
check "mesh_rcd" "$(put_of /usr/local/etc/rc.d/rustmad_mesh | grep -c '^rcvar=rustmad_mesh_enable$')" "1"

# OS image: packages from a local repository mounted read-only into the jail.
# mount: a log; `mount -p` lists what was mounted (the template checks the mount table).
fake mount 'if [ "$1" = -p ]; then cat "$TMPDIR/mounted" 2>/dev/null; exit 0; fi
echo "mount $*" >> "$CALLS"; echo "$5 $6 nullfs $4 0 0" >> "$TMPDIR/mounted"'
fake umount 'echo "umount $*" >> "$CALLS"' 
fake pkg 'echo "pkg $*" >> "$CALLS"; case "$*" in *" rquery "*" kiwix-tools") exit 0 ;; *" rquery "*) echo "$7" ;; esac; exit 0'
mkdir -p "$TMP/jroot/var/cache/rustmad-pkg" "$TMP/repo"
run proxy KIWIX_ADDR=10.0.0.2 WIKI_ADDR=10.0.0.3 RUSTMAD_PKG_REPO="$TMP/repo" JAIL_ROOT="$TMP/jroot"
check "local_repo_mounted_ro" "$(grep -c "^mount -t nullfs -o ro,nosymfollow $TMP/repo $TMP/jroot/var/cache/rustmad-pkg\$" "$CALLS")" "1"
check "local_repo_conf" "$(put_of /usr/local/etc/pkg/repos/rustmad.conf)" 'rustmad: { url: "file:///var/cache/rustmad-pkg", enabled: yes }'
check "local_repo_freebsd_off" "$(put_of /usr/local/etc/pkg/repos/FreeBSD.conf)" 'FreeBSD: { enabled: no }'
check "local_repo_used" "$(in_order "mount -t nullfs" 'pkg -j J install -y -r rustmad nginx' "umount $TMP/jroot/var/cache/rustmad-pkg")" "yes"
/bin/rm -f "$TMP/mounted"
run kiwix RUSTMAD_PKG_REPO="$TMP/repo" JAIL_ROOT="$TMP/jroot"
check "local_repo_missing_package_named" "$(grep -c 'package kiwix-tools is not in the local repository' "$TMP/out")" "1"
check "local_repo_missing_no_install" "$(grep -c 'install -y -r rustmad' "$CALLS")" "0"
check "local_repo_missing_still_unmounts" "$(grep -c '^umount ' "$CALLS")" "1"

# The mount table shows the repository elsewhere (a link swapped in): stop, install nothing,
# and unmount it at its real place.
fake mount 'if [ "$1" = -p ]; then [ -f "$TMPDIR/swapped" ] && echo "$TMPDIR/repo $TMPDIR/elsewhere nullfs ro 0 0"; exit 0; fi
echo "mount $*" >> "$CALLS"; : > "$TMPDIR/swapped"'
/bin/rm -f "$TMP/swapped"
run proxy KIWIX_ADDR=10.0.0.2 WIKI_ADDR=10.0.0.3 RUSTMAD_PKG_REPO="$TMP/repo" JAIL_ROOT="$TMP/jroot"
check "local_repo_mount_verified" "$(grep -c 'is not mounted at' "$TMP/out")" "1"
check "local_repo_unverified_no_install" "$(grep -c 'install -y -r rustmad' "$CALLS")" "0"
check "local_repo_unverified_umounts_real_place" "$(grep -c "^umount $TMP/elsewhere\$" "$CALLS")" "1"
check "local_repo_unverified_no_umount_of_jail_path" "$(grep -c "^umount $TMP/jroot" "$CALLS")" "0"
# Something is already mounted at the jail path: refuse before mounting.
fake mount 'if [ "$1" = -p ]; then echo "/other $TMPDIR/jroot/var/cache/rustmad-pkg nullfs ro 0 0"; exit 0; fi; echo "mount $*" >> "$CALLS"'
run proxy KIWIX_ADDR=10.0.0.2 WIKI_ADDR=10.0.0.3 RUSTMAD_PKG_REPO="$TMP/repo" JAIL_ROOT="$TMP/jroot"
check "local_repo_target_busy_refused" "$(grep -c 'already has a mount' "$TMP/out")" "1"
check "local_repo_target_busy_no_mount" "$(grep -c '^mount -t' "$CALLS")" "0"

# OS image: prebuilt binaries — no Rust, no source copy, no build.
B=$TMP/prebuilt
mkdir -p "$B"
for b in rustmad-core rustmad-fetch rustmad-maps rustmad-mesh sausagewiki versatiles; do echo "bin-$b" > "$B/$b"; done
echo assets-tar > "$B/maps-assets.tar"
: > "$TMP/core.toml"; : > "$TMP/fetch.toml"; : > "$TMP/maps.toml"; : > "$TMP/mesh.toml"
no_build() { grep -c 'cargo\|install -y rust\|archive --prefix\|delete -y rust' "$CALLS"; }
run rustmad-core CORE_TOML="$TMP/core.toml" RUSTMAD_PREBUILT_DIR="$B"
check "prebuilt_core_no_cargo" "$(no_build)" "0"
check "prebuilt_core_bin" "$(put_of /usr/local/bin/rustmad-core)" "bin-rustmad-core"
run rustmad-fetch FETCH_TOML="$TMP/fetch.toml" RUSTMAD_UID=8090 RUSTMAD_PREBUILT_DIR="$B"
check "prebuilt_fetch_no_cargo" "$(no_build)" "0"
check "prebuilt_fetch_bin" "$(put_of /usr/local/bin/rustmad-fetch)" "bin-rustmad-fetch"
check "prebuilt_fetch_curl_kept" "$(grep -c 'install -y curl' "$CALLS")" "1"
run rustmad-maps MAPS_TOML="$TMP/maps.toml" RUSTMAD_PREBUILT_DIR="$B"
check "prebuilt_maps_no_cargo" "$(no_build)" "0"
check "prebuilt_maps_bin" "$(put_of /usr/local/bin/rustmad-maps)" "bin-rustmad-maps"
check "prebuilt_maps_versatiles" "$(put_of /usr/local/bin/versatiles)" "bin-versatiles"
check "prebuilt_maps_assets_unpacked" "$(grep -c 'jexec -U rustmad J tar -xf - -C /var/db/rustmad-maps' "$CALLS")" "1"
check "prebuilt_maps_no_download" "$(grep -c 'fetch-assets' "$CALLS")" "0"
run rustmad-mesh MESH_TOML="$TMP/mesh.toml" RUSTMAD_PREBUILT_DIR="$B"
check "prebuilt_mesh_no_cargo" "$(no_build)" "0"
check "prebuilt_mesh_bin" "$(put_of /usr/local/bin/rustmad-mesh)" "bin-rustmad-mesh"
run sausagewiki WIKI_ADDR=10.0.0.5 RUSTMAD_PREBUILT_DIR="$B"
check "prebuilt_wiki_no_cargo" "$(no_build)" "0"
check "prebuilt_wiki_no_download" "$(grep -c 'sw.tar.gz' "$CALLS")" "0"
check "prebuilt_wiki_bin" "$(put_of /usr/local/bin/sausagewiki)" "bin-sausagewiki"
/bin/rm "$B/rustmad-mesh"
run rustmad-mesh MESH_TOML="$TMP/mesh.toml" RUSTMAD_PREBUILT_DIR="$B"
check "prebuilt_missing_binary_dies" "$(grep -c "prebuilt binary $B/rustmad-mesh is missing" "$TMP/out")" "1"

# The bundled MQTT broker: mosquitto with a password file and an ACL, no anonymous access.
run mqtt
check "mqtt_pkg" "$(grep -c 'pkg -j J install -y mosquitto' "$CALLS")" "1"
mc=$(put_of /usr/local/etc/mosquitto/mosquitto.conf)
for l in "listener 1883 0.0.0.0" "allow_anonymous false" "password_file /usr/local/etc/mosquitto/passwd" "acl_file /usr/local/etc/mosquitto/acl"; do
    check "mqtt_conf: $l" "$(printf '%s\n' "$mc" | grep -cx "$l")" "1"
done
check "mqtt_started" "$(in_order 'jexec J sysrc mosquitto_enable=YES' 'jexec J service mosquitto start')" "yes"

# llama.cpp: two servers (chat 8080, embeddings 8081) that wait for a model; no download.
run llm LLM_ENGINE=llamacpp
check "llamacpp_pkg" "$(grep -c 'pkg -j J install -y llama-cpp' "$CALLS")" "1"
check "llamacpp_no_ollama" "$(grep -c 'ollama' "$CALLS")" "0"
check "llamacpp_models_dirs" "$(grep -c 'install -d -o llm -m 750 /var/db/rustmad-llm/models/chat /var/db/rustmad-llm/models/embed' "$CALLS")" "1"
check "llamacpp_wait_script" "$(put_of /usr/local/libexec/rustmad-llm-wait.sh)" "$(cat "$REPO/deploy/llm/freebsd/llm-wait.sh")"
check "llamacpp_chat_rc" "$(put_of /usr/local/etc/rc.d/rustmad_llm_chat | grep -c 'rustmad-llm-wait.sh /var/db/rustmad-llm/models/chat 8080')" "1"
check "llamacpp_embed_rc" "$(put_of /usr/local/etc/rc.d/rustmad_llm_embed | grep -c 'rustmad-llm-wait.sh /var/db/rustmad-llm/models/embed 8081 --embedding')" "1"
check "llamacpp_started" "$(in_order 'jexec J service rustmad_llm_chat start' 'jexec J service rustmad_llm_embed start')" "yes"

# ZeroClaw: the prebuilt binary, the rustmad skills, the rc script; enabled, started later.
echo bin-zeroclaw > "$B/zeroclaw"
run zeroclaw RUSTMAD_PREBUILT_DIR="$B"
check "zeroclaw_no_cargo" "$(no_build)" "0"
check "zeroclaw_bin" "$(put_of /usr/local/bin/zeroclaw)" "bin-zeroclaw"
check "zeroclaw_skill_nav" "$(put_of /home/zeroclaw/.zeroclaw/shared/skills/nav/rustmad-navigator/SKILL.md)" "$(cat "$REPO/agent/skills/navigator.md")"
check "zeroclaw_skill_ops" "$(put_of /home/zeroclaw/.zeroclaw/shared/skills/ops/rustmad-ops/SKILL.md)" "$(cat "$REPO/agent/skills/ops.md")"
check "zeroclaw_rc" "$(put_of /usr/local/etc/rc.d/zeroclaw | grep -c 'zeroclaw daemon --host 0.0.0.0')" "1"
check "zeroclaw_enabled_not_started" "$(grep -c 'jexec J sysrc zeroclaw_enable=YES' "$CALLS") $(grep -c 'service zeroclaw start' "$CALLS")" "1 0"

finish
