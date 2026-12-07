#!/bin/sh
# Writes ~/.zeroclaw/config.toml from agent/zeroclaw.toml on EVERY start, then runs the daemon.
# The config holds nothing a human edits: the template comes with the image, the tokens
# from .env. So an update of the image brings new agents (for example navigator) and a
# new install with new tokens does not keep an old config from a leftover volume.
# Env (from .env): PROVIDER_URL, CHAT_MODEL, ZC_MCP_URL, ZC_API_TOKEN, ZC_OPS_TOKEN.
set -eu
umask 077
cfg=$HOME/.zeroclaw/config.toml
mkdir -p "$HOME/.zeroclaw"
sed -e "s|@@CHAT_MODEL@@|$CHAT_MODEL|" \
    -e "s|^uri = .*|uri = \"$PROVIDER_URL\"|" \
    -e "s|^url = \"https://rustmad.home/mcp\".*|url = \"$ZC_MCP_URL/mcp\"\nheaders = { Authorization = \"Bearer $ZC_API_TOKEN\" }|" \
    -e "s|^url = \"https://rustmad.home/mcp/ops\".*|url = \"$ZC_MCP_URL/mcp/ops\"\nheaders = { Authorization = \"Bearer $ZC_OPS_TOKEN\" }|" \
    "${AGENT_DIR:-/usr/local/share/rustmad/agent}/zeroclaw.toml" > "$cfg.new"
# The gateway is reachable only inside the compose network: no pairing.
printf '\n[gateway]\nhost = "0.0.0.0"\nport = 42617\nrequire_pairing = false\nallow_public_bind = true\n' >> "$cfg.new"
chmod 600 "$cfg.new"
mv -f "$cfg.new" "$cfg"
# Skills of the rustmad agents (bundles are declared in the template).
agent=${AGENT_DIR:-/usr/local/share/rustmad/agent}
for s in nav:rustmad-navigator:navigator.md ops:rustmad-ops:ops.md review:rustmad-reviewer:reviewer.md; do
    b=${s%%:*}; rest=${s#*:}; name=${rest%%:*}; src=${rest#*:}
    d=$HOME/.zeroclaw/shared/skills/$b/$name
    mkdir -p "$d"
    cp "$agent/skills/$src" "$d/SKILL.md"
done
exec zeroclaw daemon --host 0.0.0.0
