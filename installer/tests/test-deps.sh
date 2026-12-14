#!/bin/sh
# Service dependency graph: install order.
. "$(dirname "$0")/lib.sh"
. "$INSTALLER_LIB/common.sh"
. "$INSTALLER_LIB/deps.sh"

check "core_pulls_qdrant" "$(deps_order core)" "qdrant core"
check "order_is_stable" "$(deps_order kiwix core)" "qdrant kiwix core"
check "full_order" "$(deps_order core sausagewiki llm kiwix qdrant)" "qdrant llm kiwix sausagewiki core"
check "no_duplicates" "$(deps_order qdrant core qdrant)" "qdrant core"
check "alone" "$(deps_order kiwix)" "kiwix"
check "unknown_service_exit_2" "$( (deps_order core redis) >/dev/null 2>&1; echo $?)" "2"
msg=$( (deps_order redis) 2>&1)
case "$msg" in *"unknown service: redis (available: qdrant llm mqtt kiwix sausagewiki core fetch maps mesh sync assistant)"*) r=yes ;; *) r="$msg" ;; esac
check "unknown_service_message" "$r" "yes"
check "maps_pulls_fetch" "$(deps_order maps)" "fetch maps"
check "mesh_alone" "$(deps_order mesh)" "mesh"
check "comma_list" "$(deps_order "kiwix,core")" "qdrant kiwix core"
check "disk_core_alone" "$(INDEX=disk deps_order core)" "core"
# The bundled MQTT broker: chosen by hand, or pulled in by components in an OS image.
check "mqtt_before_core" "$(INDEX=disk deps_order core mqtt)" "mqtt core"
check "maps_no_mqtt_outside_image" "$(deps_order maps)" "fetch maps"
check "image_maps_pulls_mqtt" "$(RUSTMAD_IMAGE=1 deps_order maps)" "mqtt fetch maps"
check "image_mesh_pulls_mqtt" "$(RUSTMAD_IMAGE=1 deps_order mesh)" "mqtt mesh"
check "image_external_broker_no_mqtt" "$(RUSTMAD_IMAGE=1 MQTT_EXTERNAL=10.1.1.1 deps_order maps)" "fetch maps"
# The assistant (ZeroClaw) comes after the core and the LLM; it needs the core; OS image only.
check "image_assistant_order" "$(RUSTMAD_IMAGE=1 INDEX=disk deps_order assistant llm core)" "llm core assistant"
check "image_assistant_pulls_core" "$(RUSTMAD_IMAGE=1 INDEX=disk deps_order assistant)" "core assistant"
check "assistant_outside_image_exit_2" "$( (INDEX=disk deps_order core assistant) >/dev/null 2>&1; echo $?)" "2"

finish
