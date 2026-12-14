# Node sync (`rustmad-sync`)

Node sync moves the data of one rustmad node to a new node, and keeps the two nodes in step
after that. A typical case: a home node with all the books, maps and models, and a laptop
that you take away without a network.

## What it does

- **Migration.** At the first boot of a new node, the installer finds the home node, pairs
  with it and copies the data you choose. The kinds you choose stay the kinds of later syncs.
  The first time, the home node hashes its files before it lists them: on a big library this
  takes a long time, and the new node waits.
- **Two-way sync.** After that, each node takes from the other what it does not have. The
  sync runs every hour (`schedule_mins` in `sync.toml`, `0` — only on request) and on **Sync now**.
- **Append only.** A sync adds and never deletes. A file deleted on one node stays on the
  other node.

| Kind | What moves | Rule |
|---|---|---|
| `books` | ZIM files of the library | files the other node does not have |
| `uploads` | uploaded files of the library | the same |
| `index` | the search index of the library | copied when both nodes use the same embed model; otherwise new documents are indexed on this node |
| `maps` | map regions (tiles and road data) | union of regions at the same max zoom; the road graph and sea data are built again on this node, without a network |
| `models` | the chat and embed models of the LLM | files the other node does not have |
| `wiki` | wiki pages | new pages are copied; a page changed on both nodes is merged |

**Never synced:** search history, chat sessions, settings, tokens, keys, certificates.

## Find and pair

1. On the home node: **Settings → Sync → Allow a new node**. The node shows a code of 8
   characters. The code works once, for 10 minutes. Five wrong tries burn it.
2. On the new node (first boot), answer **Search the local network for a rustmad node?**:
   - **Yes** — mDNS (`_rustmad._tcp`), then a scan of the own /24 on port 443;
   - **I will give the IP address** — the same check on that address;
   - **No** — the install goes on without the home node.
3. Type the code. The new node keeps the home node's TLS certificate fingerprint and uses
   only that certificate after this.

Each node can have one peer. To pair with another node, use **Break pair** first (data stays on both nodes).

**Check what you pair with.** The search shows the name and the address of each node. Pair
only with the address of your home node: the code goes to the node you choose. A file of
answers (no screens) takes only a given address (`SYNC_PEER=<IP>`), never a search.

## Choose what to take

The new node shows a list of kinds with their sizes (all on). Then:

- **Disk.** When the selection plus 10 % is more than the free space, a warning shows the
  numbers. The default button is **Choose less**.
- **Graphics card.** Without an NVIDIA, AMD or Intel Arc card, a chat model bigger than
  5 GiB (or half of the memory) gets a warning: it answers slowly. It is still taken.

A failed migration does not stop the install. Open **Settings → Sync → Sync now** to go on.

## Wiki merge and "Pages to check"

A page changed on only one node is copied. A page changed on both nodes is merged line by
line from the last common version. When the same lines changed on both nodes, the page
keeps both versions as quotes:

```
> **Version from home:**
> ...
```

These pages show under **Settings → Sync → Pages to check**. Open each, keep the right
text, then click **Done**.

## Mesh link

The new node can keep a link with the home node over a Meshtastic or MeshCore radio:

1. Install the Meshtastic or MeshCore app on your phone.
2. Set the radio to the home channel and its key.
3. Add the home BBS node to the favourites.
4. Send `help`.
5. On the home node, add this radio to the BBS allowlist (**Settings → Mesh**). Without it
   only public sources answer. See [mesh-bbs.md](mesh-bbs.md).

## Network

Peers talk over https on port 443 through the proxy of each node. The proxy answers only
`/sync/*` and `/.well-known/rustmad` for an IP address; it closes the rest. Every peer
request is signed (HMAC with the pair key, a nonce, a 300 s window); the clocks may differ,
the node learns the offset.

`GET https://<ip>/.well-known/rustmad` (no token) answers the name, the version and the
sync protocol. Nothing else is public.

## Commands

| Command | Does |
|---|---|
| `rustmad-sync discover [--timeout N]` | one JSON line per node found |
| `rustmad-sync check <ip>` | exit 3: not rustmad; 4: an old version without sync |
| `rustmad-sync pair <ip> <code> --out <file> --name <own name> --self-url <own url>` | pairs, writes the peer file |
| `rustmad-sync plan <peer file> [--summary]` | what the peer offers, with sizes |
| `rustmad-sync run --config <file> [--kinds a,b] [--first]` | one sync in the foreground |

## Answers file keys

| Key | Values |
|---|---|
| `SYNC_PEER` | the IP address of the home node; empty — no sync |
| `SYNC_CODE` | the pair code |
| `SYNC_KINDS` | `all` or a comma list of `books uploads index maps models wiki` |
| `SYNC_MESH_HELP` | `1` — print the mesh link steps |

## Install

### What you need

- A **home node**: a rustmad node with your data, installed with the FreeBSD installer or
  from the OS image, with the `sync` service.
- A **new node**: a laptop, mini PC or VM for the OS image, or a FreeBSD 15 host for
  `installer/install.sh`.
- Both nodes on the same local network. The new node reaches the home node on port 443.

### 1. Add sync to the home node

On the home node host, run:

```sh
sh installer/install.sh add sync
```

The OS image has `sync` already when you chose it at the first boot. The installer makes the
`rustmad-sync` jail and opens the sync routes on the proxy.

### 2. Get a pair code on the home node

Open **Settings → Sync → Allow a new node**. The page shows a code of 8 characters. The code
works once, for 10 minutes.

### 3a. A new node from the OS image

1. Write the image to a USB stick (see [images.md](images.md)) and boot the new node from it.
2. The first boot asks **Search the local network for a rustmad node?** Choose **Yes**, or
   **I will give the IP address** and type the address of the home node.
3. Choose the home node in the list. Check the name and the address.
4. Type the pair code from step 2.
5. Choose what to take (all kinds are on; Enter keeps them). Read the disk and graphics card
   warnings.
6. The install goes on. After it, the migration starts: the console shows the progress.
   The first time, the home node hashes its files before it lists them: on a big library
   this takes a long time.

For an install without screens, put `SYNC_PEER`, `SYNC_CODE` and `SYNC_KINDS` in the
answers file (see [Answers file keys](#answers-file-keys)).

### 3b. A new node on a FreeBSD host

1. Install rustmad with the `sync` service:

   ```sh
   sh installer/install.sh --services=…,sync
   ```

2. Pair with the home node (the code from step 2; `<own IP>` is the address of this host):

   ```sh
   jexec -U rustmad rustmad-sync rustmad-sync pair <home IP> <code> \
       --out /var/db/rustmad-sync/peer.json --name "$(hostname -s)" --self-url https://<own IP>
   ```

3. Take the data (`--kinds` is optional; without it all kinds are taken):

   ```sh
   jexec -U rustmad rustmad-sync rustmad-sync run \
       --config /usr/local/etc/rustmad/sync.toml --first --kinds books,index,wiki
   ```

### 4. After the migration

The nodes sync every hour and on **Settings → Sync → Sync now**. Later syncs take the kinds
you chose at the migration. A failed migration goes on with **Sync now**.

### What the installer does

`install.sh --services=…,sync` makes the `rustmad-sync` jail. The installer shares the
library of the core, the maps folder and the models folder into it (nullfs), writes the
tokens through stdin only, and opens the sync routes on the proxy. `install.sh remove sync`
drops the shares and closes the routes again. A component that wants its files synced
declares a kind: see [component-contract.md §12](component-contract.md#12-sync-kinds).
