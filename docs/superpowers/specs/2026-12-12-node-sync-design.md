# Node sync: copy a filled rustmad node to a new machine and keep the two in step

Status: design, 2026-12-12. Builds on the OS images design
(`2026-12-10-os-images-design.md`) and the FreeBSD image (branch `images-freebsd`).

## Intent

A person has a filled rustmad node at home: books (ZIM), uploads, indexes, maps of land and
sea, AI models, the wiki. They install the rustmad image on a laptop that will later have
no internet. During the install, while the laptop is still on the home LAN, the installer
finds the home node and copies everything to the laptop. After the install the laptop
has the whole knowledge base: search, chat, maps, wiki, without any network.

Later, when both machines are on the same LAN again, they sync: new items on either node
go to the other. The laptop in the field gathers new data too (for example, news from
open LoRa channels, a future scanner), and that data goes home.

## Goals

- **Find the node.** The first-boot installer asks: "Search the local network for a
  rustmad node?" — **Yes** / **I will give the IP address** / **No**.
  - **No** — the install goes on as today.
  - **Yes** — mDNS first (`_rustmad._tcp`), then a scan of the own /24 on port 443. Each
    candidate is checked (below). Several found → a list. None found → Retry / Give the IP /
    Skip.
  - **IP** — the same check on the given address. Not rustmad, or too old → a clear message
    and Retry / Give the IP / Skip.
- **Check.** `GET https://<ip>/.well-known/rustmad` without a token answers the node name,
  the version and whether it supports sync. The TLS certificate is not trusted at this
  step; trust comes from the pairing code. After pairing the new node pins the
  certificate fingerprint of the peer.
- **Pair with a code.** On the old node, in the UI (ops): "Allow a new node". It shows a
  one-time code (8 characters, no look-alike letters), valid 10 minutes, for one node,
  with at most 5 tries. The person types it in the installer. The two nodes then keep a
  pair key; later syncs need no code. Either node can break the pair (UI, Settings).
- **Choose what to copy.** One screen, every box on by default: the
  knowledge base (all books, or a list to pick from), uploads, indexes, maps of land,
  maps of sea, AI models, the wiki. Search/chat history is not synced (it stays in the
  browser). Every screen passes with **Enter**.
- **Warnings before the copy.**
  - Disk: the selected size + 10 % against the free space of the target pool. If it does
    not fit: a warning with the numbers, and the default button becomes "Choose less".
  - GPU: no GPU found and a chat model that is too big for the CPU (file > 5 GiB, or
    > 50 % of the RAM) → a warning on that model; its box stays on, the person decides.
- **Mesh (optional).** "Keep a link with the home node over Meshtastic/MeshCore?" Yes →
  a screen with steps: install the client app (Meshtastic or MeshCore), set the radio to
  the home channel, add the home BBS node to favourites, send `help`; and a reminder to
  add the new radio to the BBS allowlist on the home node (else it gets only public
  sources). Data sync never goes over the mesh: LoRa is too slow.
- **Copy after the install.** The migration starts when the services are up. Progress
  (done/total, %, ETA) is on the console, in the installer log and in Status. When it
  ends, the laptop works offline with everything copied.
- **Sync.** On request (UI button) and on a schedule (default every hour, setting). The
  node checks whether the peer is reachable; if yes, it syncs quietly. Two-way,
  **append only**: an item missing on one side is copied there. A delete is not
  propagated: an item deleted on one node stays on the other.

## Non-goals

- Deletes propagated between nodes (option C in the discussion).
- Sync over the mesh or over the internet. Same LAN only.
- More than two nodes in one pair set (a node may have several pairs later; v1: one peer).
- Search and chat history: it stays in the browser (decided 2026-12-12).
- Sync of secrets and node identity: ops/API tokens, TLS keys, the Meshtastic node config,
  the pair keys of other peers. The new node has its own.
- Old nodes without the sync component: they must be updated first.

## Anti-goals

- Any LAN device that can read the knowledge base without the code. The sync API answers
  only to a paired peer; `/.well-known/rustmad` reveals only name, version, capability.
- A sync that loses data: no item is ever deleted by sync, and a wiki edit is never
  lost (a merge keeps both sides' text).
- A sync that makes search or the UI slow: transfers run in their own service with a
  bandwidth and I/O limit.

## Approaches

1. **A new component `rustmad-sync` in its own jail (chosen).** Like `rustmad-fetch`: it
   gets the data folders of each component through nullfs, talks sync↔sync over HTTPS
   through the proxy with the pair key, builds a manifest, copies what is missing with
   resume, shows progress in Status. In Docker Compose it is one more service. Cost: a
   new jail and new shares in the installer.
2. Sync inside the core. No new jail, but hours-long transfers share the process with
   search and UI, and every component needs its own export/import API.
3. rsync over ssh between the hosts. Quick, but ssh keys give far more power than needed,
   paths differ between jails and Docker, append-only needs own logic, progress in the UI
   is hard.

The person chose 1.

## Design

### Data and how each kind syncs

| Kind | Where (FreeBSD jail) | Item id | How |
|---|---|---|---|
| Books (ZIM) | kiwix `/var/db/kiwix/zim`, core library | file name + size + sha256 | copy file, then the kiwix library sync adds it |
| Uploads | core `/var/db/rustmad/library` | sha256 | copy file + its manifest entry |
| Index | Qdrant | document id | first migration: Qdrant snapshot per collection; later: the points of documents missing on this side (vectors included), only if both nodes use the same embed model and dimension; else the document is indexed locally |
| Maps (land, sea) | maps `/var/db/rustmad-maps` | file name + sha256 | copy region files and their metadata |
| Models | host `/var/db/rustmad-llm/models/{chat,embed}` | file name + sha256 | copy `.gguf`; a peer on Ollama exports its model blobs (GGUF) under the model name |
| Wiki | sausagewiki sqlite | article slug + revision | merge (below) |
| LoRa news (future) | its component's folder | message id | append |

Every component that has data to sync gets a **sync contract** entry (extends
`docs/component-contract.md`): the folder(s), the id rule, and a "new item" hook (so kiwix
re-reads its library, the core indexes or imports points). A future component (the LoRa
scanner) joins sync by declaring the same entry.

### Protocol (sync↔sync, HTTPS through the proxy, `/sync/…`)

- `POST /sync/pair` — code → pair key (both sides store it, mode 600 in the sync jail).
- `GET /sync/manifest?kind=…&since=…` — items with id, size, hash; paged.
- `GET /sync/item/{kind}/{id}` — the bytes, with `Range` (resume).
- `GET /sync/index/{collection}/snapshot`, `GET /sync/index/points?doc=…`.
- Every call carries an HMAC of the pair key; the peer certificate is pinned at pairing.
- A received item is written to a temp file, its hash is checked, then it is renamed into
  place and the hook runs. A failed or partial item is retried on the next run.

### Installer

- New first-boot screens (dialog, same style as today): find node → pair code → choose
  data (with the size and the warnings) → mesh link → normal install questions.
- The answers file gets keys for unattended use: `SYNC_PEER` (IP or `auto`), `SYNC_CODE`,
  `SYNC_KINDS` (default `all`), `SYNC_MESH_HELP` (0/1).
- `rustmad-sync` is a service in `installer/lib/deps.sh`; it is pulled in when a peer is
  given, and can be added later from the UI.
- Disk check: `zfs list -Hp -o avail` of the target pool. GPU check: `pciconf -lv` display
  class (FreeBSD), `/sys/class/drm` (Linux).

### UI

- Settings → Sync: the peer, last sync, next sync, schedule, "Sync now", "Break pair",
  "Allow a new node" (shows the code).
- Status: the sync service and its progress.

### Wiki merge (decided 2026-12-12: merge)

- For each page the sync stores, per peer, the **base**: the page text and revision at the
  last successful sync.
- Changed on one side only → the new revisions go to the other side, author and time kept.
- Changed on both sides → a three-way line merge (base, ours, theirs; the same kind of
  merge sausagewiki uses for concurrent edits). Clean → one new revision "merged from
  <peer>" on both nodes.
- Conflict (the same lines changed differently) → the merged revision keeps **both**
  texts of each conflicting block, marked with a visible note ("Version from <node>"),
  and the page is listed in Settings → Sync → "Pages to check". No text is lost; a person
  tidies it in the wiki editor.
- A page new on one side → copied. A page with the same slug created on both sides with
  no base → merged with an empty base (both texts kept if they differ).
- Writes go through the sausagewiki HTTP API, not into its sqlite file, so its history
  and search stay right.

## Left to the builder

- mDNS implementation (an mDNS responder in the sync service, or the system daemon).
- Scan limits: the own /24 only, at most 64 parallel probes, 1 s timeout per host.
- Schedule and bandwidth/I/O limit values.
- The exact Qdrant API calls (snapshot, scroll by document id, upsert).
- The Ollama blob export details.
- The line-merge library (e.g. `diffy`, which sausagewiki uses).
