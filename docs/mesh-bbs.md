# Mesh BBS (`rustmad-mesh`)

The mesh BBS answers questions that arrive as direct messages over a
Meshtastic network. It searches the rustmad library and sends a short answer
back over the radio. It does not report the state of your home.

## How it works

1. A person sends a direct message to your node.
2. The BBS reads it through the node's HTTP API.
3. The BBS asks the core (`/mesh/ask`). The core LLM answers in at most 350 bytes.
4. If the LLM is not available, the BBS sends the found items: a title and the first sentence of each.
5. A long answer is cut into packets of at most 200 bytes, marked `1/3`, `2/3`, `3/3`.

## Commands

| Send | Result |
|------|--------|
| any text | a question to the library |
| `1`, `2`, `3` | more text of a found item |
| `+` | the rest of the last answer |
| `help` or `?` | the help text |

A session keeps the last answer for 30 minutes (setting `session_ttl_secs`).

## Modes and scope

| Mode | Who gets an answer | What it searches |
|------|--------------------|------------------|
| `allowlist` | only your nodes | the whole library |
| `open` | everyone | your nodes: the whole library; others: public sources only |

Public sources are ZIM files and the wiki. Your uploads (PDF, notes, audio) are
never shown to a node that is not on the list.

### Trust of a node

Anyone with the channel key can put any `from` number on a packet. So the BBS
trusts a node on the list only when:

- the message came PKI-encrypted (Meshtastic firmware 2.5 or later), and
- the sender key matches the key the BBS pinned on the first message from that node.

A node on the list without PKI, or with another key, is a stranger: silence in
`allowlist` mode, public sources in `open` mode. If you re-flash your node, its
key changes: remove it from the list, save, add it again.

## Limits (defaults)

| Setting | Default |
|---------|---------|
| one request per node | every 30 s |
| packets sent | at most 6 per minute |
| packets per answer | at most 3 |
| gap between packets | 5 s |
| packet size | 200 bytes |
| requests for the whole BBS | at most 12 per minute |
| answers worked out at once | at most 4 |
| journal kept | 30 days |

Each packet waits 30 s for an acknowledgement and is sent again once.

## Set up the node

- Any role that receives direct messages works (`CLIENT`, `CLIENT_BASE`).
- Turn on the HTTP API (Wi-Fi or Ethernet node) and note its address.
- Use firmware 2.5 or later on your own nodes: PKI is needed for the full library.

## Install

FreeBSD jails:

```sh
MESH_NODE_URL=http://<node address> sh installer/install.sh add mesh
```

Docker or local: choose the `mesh` component, then set `[node] http_url` in
`mesh.toml` and restart the service.

Then open **Mesh BBS** in the rustmad menu: check the node link, add your
nodes (`!a1b2c3d4`), choose the mode, turn the BBS on.

## Risk: the HTTP API has no password

The Meshtastic HTTP API does not ask for a password. Any device on your network
can read messages and send through the node. Do this:

- Let only the BBS reach the node (a firewall rule or a separate network).
- Or wait for the USB-serial link (planned): it needs no network.
